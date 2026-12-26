use arcweft_agent_protocol::image::{
    AgentImageComposition, AgentImageKind, AgentImageResource, AgentImageScope,
};
use arcweft_agent_protocol::protocol::CaptureFormat;

fn imq_is_available() -> bool {
    Command::new("imq")
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

enum NativeCliInput {
    Source(PathBuf),
    Temporary(crate::fixture_source::TemporarySource),
    Profile {
        manifest: PathBuf,
        name: &'static str,
    },
}

struct NativeCliFixture {
    input: NativeCliInput,
    entry: EntryRuntimeId,
}

impl NativeCliFixture {
    fn new(input: NativeCliInput, entry: &str) -> Self {
        Self {
            input,
            entry: EntryRuntimeId::from_source_entity_body(entry).expect("fixture entry ID"),
        }
    }

    fn checked_in(path: PathBuf, entry: &str) -> Self {
        Self::new(NativeCliInput::Source(path), entry)
    }

    fn checked_in_profile(manifest: PathBuf, name: &'static str, entry: &str) -> Self {
        Self::new(NativeCliInput::Profile { manifest, name }, entry)
    }

    fn path(&self) -> &Path {
        match &self.input {
            NativeCliInput::Source(path) => path,
            NativeCliInput::Temporary(path) => path,
            NativeCliInput::Profile { manifest, .. } => manifest,
        }
    }

    fn agent_command(&self, operation: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arcw"));
        command.arg("agent").arg(operation);
        if let NativeCliInput::Profile { manifest, name } = &self.input {
            command
                .arg("--manifest-path")
                .arg(manifest)
                .arg("--profile")
                .arg(name);
        } else {
            command
                .arg(self.path())
                .arg("--entry")
                .arg(self.entry.public_label().as_str());
        }
        command
    }

    fn text_capture(&self, target: NativeTextCaptureTarget) -> NativeTextCapture {
        let mut command = self.agent_command("observe");
        command.args(["--json", "--mode", "drain", "--max-ops", "64"]);
        NativeTextCapture {
            command,
            target,
            step: None,
        }
    }
}

/// Caller-authored text identity. The command resolves this against an issued
/// observation with the same explicit launch, step, viewport and sample inputs.
/// Object descriptors are returned by that observation and never decoded here.
#[derive(Clone, Copy)]
struct NativeTextCaptureTarget {
    dialogue: u64,
    entry: u64,
    element: Option<NativeTextElementTarget>,
}

#[derive(Clone, Copy)]
enum NativeTextElementTarget {
    Page(usize),
    Line(usize),
    Run(usize),
    Ruby(usize),
    Glyph {
        index: usize,
        range: arcweft_text_model::RichTextRange,
    },
    Cluster {
        index: usize,
        range: arcweft_text_model::RichTextRange,
    },
}

impl NativeTextCaptureTarget {
    const fn content(dialogue: u64, entry: u64) -> Self {
        Self {
            dialogue,
            entry,
            element: None,
        }
    }
    const fn element(dialogue: u64, entry: u64, element: NativeTextElementTarget) -> Self {
        Self {
            dialogue,
            entry,
            element: Some(element),
        }
    }

    fn matches(
        self,
        catalog: &arcweft_agent_protocol::text_context::AgentTextContextCatalog,
        object: &arcweft_agent_protocol::object::AgentObservedObject,
    ) -> bool {
        let Some(reference) = &object.text_context else {
            return false;
        };
        let entry = catalog
            .resolve(reference)
            .expect("issued fixture reference resolves");
        if !matches!(entry.owner.kind, arcweft_text_model::PreparedTextOwnerKind::DialogueView { dialogue, entry, role: arcweft_text_model::DialoguePreparedTextRole::Content, .. } if dialogue == self.dialogue && entry == self.entry)
        {
            return false;
        }
        match (self.element, object.rich_text_ref.as_ref()) {
            (None, None) => true,
            (Some(expected), Some(actual)) => expected.matches(actual),
            _ => false,
        }
    }
}

impl NativeTextElementTarget {
    fn matches(self, actual: &arcweft_agent_protocol::rich_text::AgentRichTextElementRef) -> bool {
        use arcweft_agent_protocol::rich_text::AgentRichTextElementKind as Kind;
        match self {
            Self::Page(page) => {
                actual.kind == Kind::TextPage && actual.page == page && actual.index == page
            }
            Self::Line(index) => actual.kind == Kind::TextLine && actual.index == index,
            Self::Run(index) => actual.kind == Kind::TextRun && actual.index == index,
            Self::Ruby(index) => actual.kind == Kind::Ruby && actual.index == index,
            Self::Glyph { index, range } => {
                actual.kind == Kind::TextGlyph && actual.index == index && actual.range == range
            }
            Self::Cluster { index, range } => {
                actual.kind == Kind::GlyphCluster && actual.index == index && actual.range == range
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ClusterSample {
    text: &'static str,
    range: arcweft_text_model::RichTextRange,
}

impl ClusterSample {
    const fn at(start: usize, text: &'static str) -> Self {
        Self {
            text,
            range: arcweft_text_model::RichTextRange::new(start, start + text.len()),
        }
    }

    fn find_in(self, report: &serde_json::Value) -> &serde_json::Value {
        find_rich_text_cluster_object(
            report,
            self.text,
            self.range.start as u64,
            self.range.end as u64,
        )
    }

    const fn capture(self, index: usize) -> NativeTextCaptureTarget {
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index,
                range: self.range,
            },
        )
    }
}

/// One CLI option and the independent protocol values expected for a text crop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct NativeCaptureCase {
    argument: &'static str,
    kind: AgentImageKind,
    composition: AgentImageComposition,
}

impl NativeCaptureCase {
    const MASK: Self = Self {
        argument: "mask",
        kind: AgentImageKind::Mask,
        composition: AgentImageComposition::MaskAttachment,
    };
    const OBJECT_ID: Self = Self {
        argument: "object-id",
        kind: AgentImageKind::ObjectId,
        composition: AgentImageComposition::ObjectIdAttachment,
    };
    const COLOR: Self = Self {
        argument: "color",
        kind: AgentImageKind::Color,
        composition: AgentImageComposition::MaskedFramebufferCrop,
    };
}

impl NativeCaptureCase {
    #[track_caller]
    fn assert_crop_with_transparency(
        self,
        report: &serde_json::Value,
        object: &serde_json::Value,
        path: &Path,
    ) {
        let transparent = self.assert_crop(report, object, path);
        assert!(
            transparent > 0,
            "no space around the glyphs in {}",
            path.display()
        );
    }

    /// A tightly fitted ruby may fill the entire crop.
    #[track_caller]
    fn assert_crop(
        self,
        report: &serde_json::Value,
        object: &serde_json::Value,
        path: &Path,
    ) -> u64 {
        let image = &report["images"][0];
        let bounds = &object["bbox"];
        assert_eq!(image["scope"]["id"], object["id"]);
        assert_eq!(image["crop_origin"]["x"], bounds["x"]);
        assert_eq!(image["crop_origin"]["y"], bounds["y"]);
        assert_eq!(image["width"], bounds["width"]);
        assert_eq!(image["height"], bounds["height"]);

        let bytes = fs::read(path).expect("read text attachment");
        let (pixels, tail) = bytes.as_chunks::<4>();
        let file = path.display();
        assert!(tail.is_empty(), "incomplete RGBA pixel at {file}");
        let area = image["width"].as_u64().unwrap() * image["height"].as_u64().unwrap();
        assert_eq!(pixels.len() as u64, area);
        let occupied = image["content_pixels"].as_u64().unwrap();
        assert!(occupied > 0, "empty text attachment: {file}");
        let transparent = pixels.iter().filter(|pixel| pixel[3] == 0).count() as u64;
        assert_eq!(area - transparent, occupied, "coverage mismatch at {file}");
        if self == Self::OBJECT_ID {
            assert_raw_object_id_tint_bytes(
                &bytes,
                agent_object_id_color_from_json(object),
                occupied,
                file,
            );
        }
        transparent
    }
}

impl std::fmt::Display for NativeCaptureCase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.argument)
    }
}

struct NativeTextCapture {
    command: Command,
    target: NativeTextCaptureTarget,
    step: Option<u32>,
}

impl NativeTextCapture {
    fn at_step(mut self, step: u32) -> Self {
        self.step = Some(step);
        self
    }

    fn at_time(mut self, seconds: &str) -> Self {
        self.command.args(["--capture-time", seconds]);
        self
    }

    fn viewport(mut self, width: u32, height: u32) -> Self {
        self.command.arg("--viewport-width").arg(width.to_string());
        self.viewport_height(height)
    }

    fn viewport_height(mut self, height: u32) -> Self {
        self.command
            .arg("--viewport-height")
            .arg(height.to_string());
        self
    }

    fn local_dev(mut self) -> Self {
        self.command.args(["--content-policy-mode", "local-dev"]);
        self
    }

    #[track_caller]
    fn png(self, path: &Path) -> serde_json::Value {
        self.save(path, CaptureFormat::Png, None)
    }

    #[track_caller]
    fn rgba(self, path: &Path) -> serde_json::Value {
        self.save(path, CaptureFormat::RawRgba, None)
    }

    #[track_caller]
    fn attachment(self, path: &Path, case: NativeCaptureCase) -> serde_json::Value {
        self.save(path, CaptureFormat::RawRgba, Some(case))
    }

    #[track_caller]
    fn save(
        mut self,
        path: &Path,
        format: CaptureFormat,
        case: Option<NativeCaptureCase>,
    ) -> serde_json::Value {
        if let Some(step) = self.step {
            self.command.arg("--capture-step").arg(step.to_string());
        } else {
            self.command.args(["--steps", "4"]);
        }
        // Both executions share the launch, clock and viewport. Select only an ID
        // actually issued by the first observation.
        let observed = self.command.output().expect("run native observation");
        assert!(
            observed.status.success(),
            "{:?}: {}",
            self.command,
            String::from_utf8_lossy(&observed.stderr)
        );
        let report = arcweft_agent_protocol::observation::AgentObservationReport::decode_json(
            &observed.stdout,
        )
        .expect("decode native text observation");
        let mut matching = report
            .objects
            .iter()
            .filter(|object| self.target.matches(&report.text_contexts, object));
        let object = matching.next().expect("text target is present");
        assert!(
            matching.next().is_none(),
            "ambiguous text target at {}",
            path.display()
        );

        let (encoding, mime) = match format {
            CaptureFormat::RawRgba => ("raw-rgba", "application/octet-stream"),
            CaptureFormat::Png => ("png", "image/png"),
        };
        self.command
            .args(["--image", encoding])
            .arg("--out")
            .arg(path);
        if let Some(case) = case {
            self.command.args(["--capture", case.argument]);
        }
        self.command.arg("--object").arg(&object.id);
        let captured = self.command.output().expect("capture native text");
        assert!(
            captured.status.success(),
            "{:?}: {}",
            self.command,
            String::from_utf8_lossy(&captured.stderr)
        );
        let json: serde_json::Value =
            serde_json::from_slice(&captured.stdout).expect("decode capture report");
        let image: AgentImageResource = serde::Deserialize::deserialize(&json["images"][0])
            .expect("decode the issued image metadata");
        assert!(
            matches!(
                &image.scope, AgentImageScope::Object { id } if id == &object.id
            ),
            "unexpected capture scope: {:?}",
            image.scope
        );
        assert_eq!(image.mime_type, mime);
        if let Some(case) = case {
            assert_eq!(image.kind, case.kind);
            assert_eq!(image.composition, case.composition);
        } else {
            assert_eq!(image.kind, AgentImageKind::Color);
        }
        if format == CaptureFormat::RawRgba {
            let pixels = u64::from(image.width) * u64::from(image.height);
            assert_eq!(fs::metadata(path).unwrap().len(), 4 * pixels);
        }
        json
    }
}

fn agent_object_id_color_from_json(object: &serde_json::Value) -> [u8; 4] {
    let color: arcweft_agent_protocol::geometry::AgentRgbaColor =
        serde::Deserialize::deserialize(&object["capture_refs"]["object_id_color"])
            .expect("observed object has an RGBA identity");
    [color.red, color.green, color.blue, color.alpha]
}

fn assert_raw_object_id_tint(
    raw_path: &Path,
    expected: [u8; 4],
    content_pixels: u64,
    context: &str,
) {
    let bytes = fs::read(raw_path).expect("read object ID crop");
    assert_raw_object_id_tint_bytes(&bytes, expected, content_pixels, context);
}

fn assert_raw_object_id_tint_bytes(
    bytes: &[u8],
    expected: [u8; 4],
    content_pixels: u64,
    context: impl std::fmt::Display,
) {
    let opaque = opaque_pixel_count(bytes);
    let tinted_color = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| {
            pixel[3] >= 128
                && pixel[0].abs_diff(expected[0]) <= 24
                && pixel[1].abs_diff(expected[1]) <= 24
                && pixel[2].abs_diff(expected[2]) <= 24
        })
        .count();
    assert_eq!(opaque as u64, content_pixels);
    assert!(
        tinted_color > 0,
        "{context} should contain the observed object color tint"
    );
}

fn opaque_pixel_count(bytes: &[u8]) -> usize {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[3] > 0)
        .count()
}

impl AsRef<std::ffi::OsStr> for NativeCliFixture {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.path().as_os_str()
    }
}

/// The caller authors a flow.main fixture; the helper authors its typed launch.
fn temp_native_cli_fixture(name: &str, source: &str) -> NativeCliFixture {
    let source = format!(
        "entry cli @entry.native_test {{ goto @flow.main }}
{source}"
    );
    temp_authored_native_cli_fixture(name, &source, "entry.native_test")
}

fn temp_authored_native_cli_fixture(name: &str, source: &str, entry: &str) -> NativeCliFixture {
    NativeCliFixture::new(NativeCliInput::Temporary(temp_arcw(name, source)), entry)
}

fn capture_native_png_report(source_path: &NativeCliFixture, png_path: &Path) -> serde_json::Value {
    let output = source_path
        .agent_command("observe")
        .arg("--json")
        .arg("--image")
        .arg("png")
        .arg("--out")
        .arg(png_path)
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("4")
        .arg("--max-ops")
        .arg("64")
        .output()
        .expect("arcw agent observe writes native PNG");

    assert!(
        output.status.success(),
        "native PNG capture should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = fs::read(png_path).expect("read native PNG");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    serde_json::from_slice(&output.stdout).expect("native capture report is JSON")
}

fn observe_native_dialogue_view_object_raw_report(
    source_path: &NativeCliFixture,
    raw_path: &Path,
    capture_kind: NativeCaptureCase,
) -> serde_json::Value {
    source_path
        .text_capture(NativeTextCaptureTarget::content(0, 0))
        .attachment(raw_path, capture_kind)
}

fn observe_native_rich_text_layer_report(source_path: &NativeCliFixture) -> serde_json::Value {
    observe_native_rich_text_layer_report_with_viewport(source_path, 1280, 720)
}

fn observe_native_rich_text_layer_report_with_viewport(
    source_path: &NativeCliFixture,
    viewport_width: u32,
    viewport_height: u32,
) -> serde_json::Value {
    run_native_rich_text_layer_observe(native_rich_text_layer_observe_command(
        source_path,
        viewport_width,
        viewport_height,
    ))
}

fn native_rich_text_layer_observe_command(
    source_path: &NativeCliFixture,
    viewport_width: u32,
    viewport_height: u32,
) -> Command {
    let mut command = source_path.agent_command("observe");
    command
        .arg("--json")
        .arg("--image")
        .arg("png")
        .arg("--layer")
        .arg("dialogue.rich_text")
        .arg("--viewport-width")
        .arg(viewport_width.to_string())
        .arg("--viewport-height")
        .arg(viewport_height.to_string());
    command
}

fn run_native_rich_text_layer_observe(mut command: Command) -> serde_json::Value {
    let output = command
        .arg("--page")
        .arg("0")
        .arg("--mode")
        .arg("drain")
        .arg("--steps")
        .arg("4")
        .arg("--max-ops")
        .arg("128")
        .output()
        .expect("arcw agent observe reports native rich-text layer");

    assert!(
        output.status.success(),
        "native rich-text layer observe should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("native rich-text layer report is JSON")
}

fn find_dialogue_view_object(report: &serde_json::Value) -> &serde_json::Value {
    report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| {
            object["role"] == "dialogue_view"
                && object["content"]["kind"] == "rich_text"
                && object["rich_text_ref"].is_null()
        })
        .unwrap_or_else(|| panic!("dialogue_view object should be observed: {report}"))
}

fn find_native_text_target_object(
    report: &serde_json::Value,
    target: NativeTextCaptureTarget,
) -> &serde_json::Value {
    let typed: arcweft_agent_protocol::observation::AgentObservationReport =
        serde_json::from_value(report.clone())
            .expect("the report has an admitted text context catalog");
    let matches = typed
        .objects
        .iter()
        .enumerate()
        .filter(|(_, object)| target.matches(&typed.text_contexts, object))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    assert_eq!(
        matches.len(),
        1,
        "the caller-authored target has one exact issued object: {report}"
    );
    &report["objects"][matches[0]]
}

fn issued_text_capture_uri<'a>(
    report: &'a serde_json::Value,
    target: NativeTextCaptureTarget,
    kind: &str,
    mime_type: &str,
) -> &'a str {
    let object = find_native_text_target_object(report, target);
    let captures = object["capture_refs"]["captures"]
        .as_array()
        .expect("the issued object carries capture refs");
    let matches = captures
        .iter()
        .filter(|capture| capture["kind"] == kind && capture["mime_type"] == mime_type)
        .collect::<Vec<_>>();
    assert_eq!(
        matches.len(),
        1,
        "the issued object has one capture of the requested closed format: {object}"
    );
    matches[0]["uri"].as_str().expect("issued capture URI")
}

fn find_dialogue_view_object_by_rich_text_line<'a>(
    report: &'a serde_json::Value,
    line: &str,
) -> &'a serde_json::Value {
    report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| {
            object["role"] == "dialogue_view"
                && object["content"]["kind"] == "rich_text"
                && observed_object_rich_text_line(report, object) == fixture_runtime_line(line)
        })
        .unwrap_or_else(|| {
            panic!("dialogue_view object for rich-text line `{line}` should be observed: {report}")
        })
}

fn observed_object_rich_text_frame<'a>(
    report: &'a serde_json::Value,
    object: &serde_json::Value,
) -> &'a serde_json::Value {
    assert_eq!(object["content"]["kind"], "rich_text");
    assert!(
        object["content"].get("frame").is_none(),
        "the owning catalog carries the frame once: {object}"
    );
    let catalog = &report["text_contexts"];
    assert_eq!(catalog["version"], 1);
    assert_eq!(catalog["scope"]["session_id"], report["session_id"]);
    assert_eq!(catalog["scope"]["frame_id"], report["frame_id"]);
    assert_eq!(catalog["scope"]["tick"], report["tick"]);
    assert_eq!(
        catalog["scope"]["capture_time_millis"],
        report["capture_time_millis"]
    );
    assert_eq!(object["text_context"]["scope"], catalog["scope"]);
    let owner = object["text_context"]["owner"]
        .as_u64()
        .expect("issued text context owner ordinal");
    let row = catalog["entries"]
        .as_array()
        .expect("issued text context rows")
        .iter()
        .find(|row| row["owner_ordinal"].as_u64() == Some(owner))
        .expect("the issued text context row is present");
    assert_eq!(row["content"]["kind"], "display_stage");
    &row["content"]["context"]["frame"]
}

fn fixture_runtime_line(label: &str) -> arcweft_core::plan::RuntimeLineId {
    arcweft_core::plan::RuntimeLineId::from_runtime_line_value(label)
        .expect("caller-authored runtime line identity")
}

fn observed_object_rich_text_line(
    report: &serde_json::Value,
    object: &serde_json::Value,
) -> arcweft_core::plan::RuntimeLineId {
    serde_json::from_value(observed_object_rich_text_frame(report, object)["line"].clone())
        .expect("issued frame preserves typed runtime line identity")
}

fn rich_text_text_runs<'a>(
    report: &'a serde_json::Value,
    dialogue_view: &serde_json::Value,
) -> &'a [serde_json::Value] {
    observed_object_rich_text_frame(report, dialogue_view)["display_map"]["text_runs"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("dialogue_view display_map should expose text_runs: {dialogue_view}")
        })
}

fn rich_text_text_run_has_object_proxy(
    report: &serde_json::Value,
    dialogue_view: &serde_json::Value,
    predicate: impl Fn(&serde_json::Value) -> bool,
) -> bool {
    rich_text_text_runs(report, dialogue_view)
        .iter()
        .any(|run| {
            run["presentation"]["object_proxies"]
                .as_array()
                .into_iter()
                .flatten()
                .any(&predicate)
        })
}

fn rich_text_text_run_has_transform(
    report: &serde_json::Value,
    dialogue_view: &serde_json::Value,
    predicate: impl Fn(&serde_json::Value) -> bool,
) -> bool {
    rich_text_text_runs(report, dialogue_view)
        .iter()
        .any(|run| {
            let transform = &run["presentation"]["transform"];
            !transform.is_null() && predicate(transform)
        })
}

fn assert_object_capture_ref_matches_image(
    object: &serde_json::Value,
    image: &serde_json::Value,
    kind: &str,
    mime_type: &str,
) {
    let capture = object["capture_refs"]["captures"]
        .as_array()
        .expect("object capture refs are reported")
        .iter()
        .find(|capture| capture["kind"] == kind && capture["mime_type"] == mime_type)
        .unwrap_or_else(|| panic!("object should expose {kind} {mime_type} capture ref: {object}"));
    assert_eq!(
        capture["width"], image["width"],
        "{kind} capture ref width should match actual image metadata"
    );
    assert_eq!(
        capture["height"], image["height"],
        "{kind} capture ref height should match actual image metadata"
    );
}

fn assert_native_rich_text_layer_image_has_content(report: &serde_json::Value) {
    let image = &report["images"][0];
    assert_eq!(image["kind"], "color");
    assert_eq!(image["renderer"], "native");
    assert_eq!(image["scope"]["kind"], "layer");
    assert_eq!(image["scope"]["id"], "dialogue.rich_text");
    assert_eq!(image["composition"], "masked_framebuffer_crop");
    assert_eq!(image["mime_type"], "image/png");
    assert!(image["content_pixels"].as_u64().unwrap() > 0);
}

fn find_rich_text_run_object<'a>(
    report: &'a serde_json::Value,
    text: &str,
) -> &'a serde_json::Value {
    report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| object["role"] == "rich_text_run" && object["text"] == text)
        .unwrap_or_else(|| panic!("rich-text run `{text}` should be observed: {report}"))
}

fn find_rich_text_proxy_object<'a>(
    report: &'a serde_json::Value,
    proxy_id: &str,
    text: &str,
) -> &'a serde_json::Value {
    report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| {
            object["role"] == "rich_text_proxy"
                && object["text"] == text
                && object["rich_text_ref"]["presentation"]["object_proxies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|proxy| proxy["id"] == proxy_id)
        })
        .unwrap_or_else(|| {
            panic!("rich-text proxy `{proxy_id}` for `{text}` should be observed: {report}")
        })
}

fn find_rich_text_cluster_object<'a>(
    report: &'a serde_json::Value,
    text: &str,
    range_start: u64,
    range_end: u64,
) -> &'a serde_json::Value {
    report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| {
            object["role"] == "rich_text_cluster"
                && object["text"] == text
                && object["rich_text_ref"]["range"]["start"].as_u64() == Some(range_start)
                && object["rich_text_ref"]["range"]["end"].as_u64() == Some(range_end)
        })
        .unwrap_or_else(|| {
            panic!(
                "rich-text cluster `{text}` {range_start}..{range_end} should be observed: {report}"
            )
        })
}

#[track_caller]
fn observed_text_catalog(
    report: &serde_json::Value,
) -> arcweft_agent_protocol::text_context::AgentTextContextCatalog {
    serde::Deserialize::deserialize(&report["text_contexts"])
        .expect("decode the text catalog issued with this observation")
}

/// The issued layout owns word clustering; exact scalar/grapheme requests use
/// its Glyph elements while the complete sideways word remains one cluster.
fn checked_observed_text_element(
    catalog: &arcweft_agent_protocol::text_context::AgentTextContextCatalog,
    object: &serde_json::Value,
) -> (
    arcweft_agent_protocol::text_context::AgentTextContextReference,
    arcweft_agent_protocol::rich_text::AgentRichTextElementRef,
) {
    let context = serde::Deserialize::deserialize(&object["text_context"])
        .expect("issued text context reference");
    let element =
        serde::Deserialize::deserialize(&object["rich_text_ref"]).expect("issued text element");
    catalog
        .validate_element(
            object["id"].as_str().unwrap(),
            &context,
            Some(&element),
            object["text"].as_str(),
        )
        .expect("observed text/range belongs to its exact issued element");
    let owner = catalog.resolve(&context).expect("issued text owner");
    assert_eq!(
        owner.element_parent_id(Some(&element)).unwrap().as_deref(),
        object["parent_id"].as_str()
    );
    (context, element)
}

fn assert_atomic_sideways_word<'report>(
    report: &'report serde_json::Value,
    text: &str,
    range_start: u64,
    range_end: u64,
    expected_glyphs: &[(&str, u64, u64)],
) -> &'report serde_json::Value {
    use arcweft_agent_protocol::rich_text::{AgentGlyphOrientation, AgentRichTextElementKind};

    let word = find_rich_text_cluster_object(report, text, range_start, range_end);
    let catalog = observed_text_catalog(report);
    let (context, element) = checked_observed_text_element(&catalog, word);
    assert_eq!(element.kind, AgentRichTextElementKind::GlyphCluster);
    assert_eq!(element.orientation, Some(AgentGlyphOrientation::SidewaysCw));
    let entry = catalog.resolve(&context).expect("word owner resolves");
    let layout = entry.content.layout();
    let cluster_index = u32::try_from(element.index).expect("word cluster index");
    let cluster_glyphs = layout
        .cluster_glyphs(cluster_index)
        .expect("canonical word glyphs");
    assert!(!cluster_glyphs.is_empty());

    let mut previous_ink_center = None;
    for &(glyph_text, start, end) in expected_glyphs {
        let glyph = find_rich_text_glyph_object(report, glyph_text, start, end);
        let (glyph_context, glyph_element) = checked_observed_text_element(&catalog, glyph);
        assert_eq!(glyph_context, context, "word glyph keeps its exact owner");
        assert_eq!(glyph_element.kind, AgentRichTextElementKind::TextGlyph);
        assert_eq!(
            glyph_element.orientation,
            Some(AgentGlyphOrientation::SidewaysCw)
        );
        let shaped = layout
            .glyphs
            .get(glyph_element.index)
            .expect("canonical glyph index");
        assert_eq!(
            shaped.cluster_index, cluster_index,
            "word glyph stays in the atomic cluster"
        );
        assert_eq!(
            entry
                .content
                .ranges()
                .source_to_display(shaped.source_range)
                .unwrap(),
            glyph_element.range
        );
        assert_eq!(
            glyph["bbox"], word["bbox"],
            "sideways glyph uses its owning word cell"
        );
        let ink_center = shaped.ink_bounds.y + shaped.ink_bounds.height * 0.5;
        if let Some(previous) = previous_ink_center {
            assert!(
                ink_center > previous,
                "{text}: successive glyph ink advances inside the word cell"
            );
        }
        previous_ink_center = Some(ink_center);
        assert_rich_text_object_has_mask_capture(glyph, "atomic sideways word glyph");
    }
    for glyph in cluster_glyphs {
        let range = entry
            .content
            .ranges()
            .source_to_display(glyph.source_range)
            .unwrap();
        assert!(
            expected_glyphs.iter().any(|&(_, start, end)| {
                u64::try_from(range.start).ok() == Some(start)
                    && u64::try_from(range.end).ok() == Some(end)
            }),
            "{text}: every shaped glyph retains an authored scalar/grapheme range"
        );
    }
    assert_rich_text_object_has_mask_capture(word, "atomic sideways word cluster");
    word
}

fn find_rich_text_glyph_object<'a>(
    report: &'a serde_json::Value,
    text: &str,
    range_start: u64,
    range_end: u64,
) -> &'a serde_json::Value {
    report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| {
            object["role"] == "rich_text_glyph"
                && object["text"] == text
                && object["rich_text_ref"]["range"]["start"].as_u64() == Some(range_start)
                && object["rich_text_ref"]["range"]["end"].as_u64() == Some(range_end)
        })
        .unwrap_or_else(|| {
            panic!(
                "rich-text glyph `{text}` {range_start}..{range_end} should be observed: {report}"
            )
        })
}

fn assert_sideways_cluster_glyph_cells(cluster: &serde_json::Value, glyphs: &[&serde_json::Value]) {
    assert_eq!(cluster["rich_text_ref"]["orientation"], "sideways_cw");
    let mut end = cluster["rich_text_ref"]["range"]["start"]
        .as_u64()
        .expect("cluster source start");
    for glyph in glyphs {
        assert_eq!(glyph["role"], "rich_text_glyph");
        assert_eq!(glyph["rich_text_ref"]["orientation"], "sideways_cw");
        assert_eq!(
            glyph["bbox"], cluster["bbox"],
            "glyph retains its cluster cell"
        );
        assert_eq!(glyph["rich_text_ref"]["range"]["start"], end);
        end = glyph["rich_text_ref"]["range"]["end"]
            .as_u64()
            .expect("glyph source end");
    }
    assert_eq!(cluster["rich_text_ref"]["range"]["end"], end);
}

fn find_rich_text_ruby_object(report: &serde_json::Value, index: u64) -> &serde_json::Value {
    report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| {
            object["role"] == "rich_text_ruby"
                && object["rich_text_ref"]["index"].as_u64() == Some(index)
        })
        .unwrap_or_else(|| panic!("rich-text ruby `{index}` should be observed: {report}"))
}

fn find_rich_text_page_object_by_line<'a>(
    report: &'a serde_json::Value,
    line: &str,
    page: u64,
) -> &'a serde_json::Value {
    report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| {
            object["role"] == "rich_text_page"
                && observed_object_rich_text_line(report, object) == fixture_runtime_line(line)
                && object["rich_text_ref"]["page"].as_u64().unwrap_or(0) == page
        })
        .unwrap_or_else(|| {
            panic!("rich-text page `{line}` page {page} should be observed: {report}")
        })
}

fn find_rich_text_line_object_by_line<'a>(
    report: &'a serde_json::Value,
    line: &str,
    index: u64,
) -> &'a serde_json::Value {
    report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| {
            object["role"] == "rich_text_line"
                && observed_object_rich_text_line(report, object) == fixture_runtime_line(line)
                && object["rich_text_ref"]["index"].as_u64() == Some(index)
        })
        .unwrap_or_else(|| {
            panic!("rich-text line `{line}` index {index} should be observed: {report}")
        })
}

fn first_text_run_presentation_layout(report: &serde_json::Value) -> &serde_json::Value {
    let dialogue_view = report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .find(|object| {
            object["role"] == "dialogue_view"
                && object["content"]["kind"] == "rich_text"
                && object["rich_text_ref"].is_null()
        })
        .unwrap_or_else(|| panic!("dialogue_view object should be observed: {report}"));
    let run = observed_object_rich_text_frame(report, dialogue_view)["display_map"]["text_runs"]
        .as_array()
        .expect("text runs are reported")
        .first()
        .unwrap_or_else(|| panic!("first text run should be observed: {report}"));
    &run["presentation"]["layout"]
}

fn assert_rich_text_cluster_metadata(
    report: &serde_json::Value,
    text: &str,
    range_start: u64,
    range_end: u64,
    orientation: &str,
    vertical_form: &str,
) {
    let cluster = find_rich_text_cluster_object(report, text, range_start, range_end);
    assert_eq!(cluster["rich_text_ref"]["orientation"], orientation);
    assert_eq!(cluster["rich_text_ref"]["vertical_form"], vertical_form);
}

fn assert_rich_text_hit_region_matches_bbox(
    object: &serde_json::Value,
    kind: &str,
    range_start: u64,
    range_end: u64,
) {
    let region = rich_text_hit_region(object, kind, range_start, range_end);
    assert_eq!(
        region["bbox"], object["bbox"],
        "{kind} hit region should match the observed object bbox: {object}"
    );
}

fn assert_rich_text_hit_region_matches_ref_bbox(
    object: &serde_json::Value,
    kind: &str,
    ref_bbox_key: &str,
    range_start: u64,
    range_end: u64,
) {
    let region = rich_text_hit_region(object, kind, range_start, range_end);
    assert_eq!(
        region["bbox"], object["rich_text_ref"][ref_bbox_key],
        "{kind} hit region should match {ref_bbox_key}: {object}"
    );
}

fn rich_text_hit_region<'a>(
    object: &'a serde_json::Value,
    kind: &str,
    range_start: u64,
    range_end: u64,
) -> &'a serde_json::Value {
    object["rich_text_ref"]["hit_regions"]
        .as_array()
        .unwrap_or_else(|| panic!("rich-text object should expose hit_regions: {object}"))
        .iter()
        .find(|region| {
            region["kind"] == kind
                && region["range"]["start"].as_u64() == Some(range_start)
                && region["range"]["end"].as_u64() == Some(range_end)
        })
        .unwrap_or_else(|| {
            panic!("rich-text object should expose {kind} hit region {range_start}..{range_end}: {object}")
        })
}

fn rich_text_proxy_hit_region<'a>(
    object: &'a serde_json::Value,
    proxy_id: &str,
    range_start: u64,
    range_end: u64,
) -> &'a serde_json::Value {
    object["rich_text_ref"]["hit_regions"]
        .as_array()
        .unwrap_or_else(|| panic!("rich-text object should expose hit_regions: {object}"))
        .iter()
        .find(|region| {
            region["kind"] == "text_object_proxy"
                && region["proxy_id"] == proxy_id
                && region["range"]["start"].as_u64() == Some(range_start)
                && region["range"]["end"].as_u64() == Some(range_end)
        })
        .unwrap_or_else(|| {
            panic!(
                "rich-text object should expose text_object_proxy hit region for {proxy_id} {range_start}..{range_end}: {object}"
            )
        })
}

fn presentation_tree_node<'a>(
    report: &'a serde_json::Value,
    node_id: &str,
) -> &'a serde_json::Value {
    report["presentation_tree"]["nodes"]
        .as_array()
        .unwrap_or_else(|| panic!("presentation_tree nodes are reported: {report}"))
        .iter()
        .find(|node| node["id"] == node_id)
        .unwrap_or_else(|| panic!("presentation_tree should contain node {node_id}: {report}"))
}

fn assert_rich_text_proxy_presentation_tree_node(
    report: &serde_json::Value,
    proxy_object_id: &str,
    parent_id: &str,
    proxy_id: &str,
    depth: i64,
) {
    let parent_node = presentation_tree_node(report, parent_id);
    assert!(
        parent_node["children"]
            .as_array()
            .expect("parent tree node should expose children")
            .iter()
            .any(|child| child == proxy_object_id),
        "presentation tree parent should list proxy child {proxy_object_id}: {parent_node}"
    );
    let proxy_node = presentation_tree_node(report, proxy_object_id);
    assert_eq!(proxy_node["kind"], "object");
    assert_eq!(proxy_node["parent_id"], parent_id);
    assert_eq!(proxy_node["object_id"], proxy_object_id);
    assert_eq!(proxy_node["role"], "rich_text_proxy");
    assert_eq!(proxy_node["rich_text_kind"], "text_object_proxy");
    assert_eq!(proxy_node["object_depth"], depth);
    assert_eq!(proxy_node["object_proxy_ids"][0], proxy_id);
}

fn rich_text_cluster_column_count(report: &serde_json::Value) -> usize {
    let mut columns = report["objects"]
        .as_array()
        .expect("objects are reported")
        .iter()
        .filter(|object| object["role"] == "rich_text_cluster")
        .map(|object| agent_json_bbox_x(&object["bbox"]))
        .collect::<Vec<_>>();
    columns.sort_unstable();
    columns.dedup();
    columns.len()
}

fn assert_rich_text_object_has_mask_capture(object: &serde_json::Value, context: &str) {
    assert!(
        object["capture_refs"]["captures"]
            .as_array()
            .expect("rich-text object captures are reported")
            .iter()
            .any(|capture| capture["kind"] == "mask"
                && capture["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.ends_with(".mask.rgba"))),
        "{context} should expose native mask capture refs: {object}"
    );
}

fn agent_json_bboxes_intersect(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    agent_json_bbox_x(left) < agent_json_bbox_right(right)
        && agent_json_bbox_x(right) < agent_json_bbox_right(left)
        && agent_json_bbox_y(left) < agent_json_bbox_bottom(right)
        && agent_json_bbox_y(right) < agent_json_bbox_bottom(left)
}

fn agent_json_bbox_x(bbox: &serde_json::Value) -> u64 {
    bbox["x"].as_u64().expect("bbox x is reported")
}

fn agent_json_bbox_y(bbox: &serde_json::Value) -> u64 {
    bbox["y"].as_u64().expect("bbox y is reported")
}

fn agent_json_bbox_height(bbox: &serde_json::Value) -> u64 {
    bbox["height"].as_u64().expect("bbox height is reported")
}

fn agent_json_bbox_width(bbox: &serde_json::Value) -> u64 {
    bbox["width"].as_u64().expect("bbox width is reported")
}

fn agent_json_bbox_center_x_twice(bbox: &serde_json::Value) -> u64 {
    agent_json_bbox_x(bbox)
        .saturating_mul(2)
        .saturating_add(agent_json_bbox_width(bbox))
}

fn agent_json_bbox_right(bbox: &serde_json::Value) -> u64 {
    agent_json_bbox_x(bbox) + bbox["width"].as_u64().expect("bbox width is reported")
}

fn agent_json_bbox_bottom(bbox: &serde_json::Value) -> u64 {
    agent_json_bbox_y(bbox) + bbox["height"].as_u64().expect("bbox height is reported")
}

fn assert_vertical_cluster_after(
    previous: &serde_json::Value,
    next: &serde_json::Value,
    context: &str,
) {
    assert_eq!(
        previous["bbox"]["x"], next["bbox"]["x"],
        "{context}: clusters should share the same vertical column"
    );
    let previous_y = previous["bbox"]["y"]
        .as_i64()
        .expect("previous cluster y is numeric");
    let next_y = next["bbox"]["y"]
        .as_i64()
        .expect("next cluster y is numeric");
    assert!(
        next_y > previous_y,
        "{context}: next cluster should advance downward within the column"
    );
}

fn rich_text_object_capture_uri<'a>(
    object: &'a serde_json::Value,
    kind: &str,
    mime_type: &str,
) -> &'a str {
    object["capture_refs"]["captures"]
        .as_array()
        .expect("rich-text object has capture refs")
        .iter()
        .find(|capture| capture["kind"] == kind && capture["mime_type"] == mime_type)
        .and_then(|capture| capture["uri"].as_str())
        .unwrap_or_else(|| {
            panic!("rich-text object should have {kind}/{mime_type} capture URI: {object}")
        })
}

fn assert_native_capture_has_content(report: &serde_json::Value, written_name: &str) {
    assert_eq!(report["images"][0]["kind"], "color");
    assert_eq!(report["images"][0]["renderer"], "native");
    assert_eq!(report["images"][0]["composition"], "framebuffer");
    assert_eq!(report["images"][0]["mime_type"], "image/png");
    assert_eq!(report["images"][0]["width"], 1280);
    assert_eq!(report["images"][0]["height"], 720);
    assert!(report["images"][0]["content_pixels"].as_u64().unwrap() > 0);
    assert_eq!(report["images"][0]["written"], written_name);
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    (bytes.len() >= 24 && &bytes[..8] == PNG_SIGNATURE && &bytes[12..16] == b"IHDR").then(|| {
        let width = u32::from_be_bytes(bytes[16..20].try_into().expect("IHDR width bytes"));
        let height = u32::from_be_bytes(bytes[20..24].try_into().expect("IHDR height bytes"));
        (width, height)
    })
}

fn metric_score(report: &serde_json::Value, metric_name: &str) -> f64 {
    metric_entry(report, metric_name)["score"]
        .as_f64()
        .unwrap_or_else(|| panic!("{metric_name} score should be numeric: {report}"))
}

fn metric_detail(report: &serde_json::Value, metric_name: &str, detail_name: &str) -> f64 {
    metric_entry(report, metric_name)["details"][detail_name]
        .as_f64()
        .unwrap_or_else(|| panic!("{metric_name}.{detail_name} should be numeric: {report}"))
}

fn metric_entry<'a>(report: &'a serde_json::Value, metric_name: &str) -> &'a serde_json::Value {
    report["metrics"]
        .as_array()
        .and_then(|metrics| {
            metrics
                .iter()
                .find(|metric| metric["name"].as_str() == Some(metric_name))
        })
        .unwrap_or_else(|| panic!("{metric_name} metric should be present: {report}"))
}

fn assert_metric_close(actual: f64, expected: f64, epsilon: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= epsilon,
        "{label} should be {expected}, got {actual}"
    );
}
