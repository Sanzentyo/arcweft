use arcweft_adapter_context::manifest::{
    AdapterCallableGroupIndex, AdapterCallableName, AdapterCallableOverloadIndex,
    AdapterCallableParameterIndex, AdapterCallablePath, AdapterEffectCapability,
    AdapterEnvironmentOwnerId, AdapterFunctionParam, AdapterFunctionSignature, AdapterHostCall,
    AdapterId, AdapterManifest, AdapterNominalDeclaration, AdapterNominalOwner, AdapterNominalPath,
    AdapterNominalPathPrefix, AdapterNominalPathSegment, AdapterNominalTypeRef,
    AdapterNominalVisibility, AdapterOpaqueTypeProducerId, AdapterParameterGroup,
    AdapterParameterPassing, AdapterParameterPresence, AdapterTypeKind,
};
use arcweft_desktop_contract::{CursorIcon, WindowMode};
use arcweft_rust_abi::{
    ArcweftRustManifest, ArcweftRustPackage, ArcweftRustPackageId, ArcweftRustTypeDecl,
    ArcweftRustTypeKind, ArcweftRustTypePath, ArcweftRustTypePathSegment, ArcweftRustVariant,
    ArcweftRustVariantPayload,
};

pub const DESKTOP_PLATFORM_ADAPTER_ID: &str = "desktop-platform";
pub const DESKTOP_OWNED_WINDOW_ADAPTER_ID: &str = "desktop-window-owned";
pub const DESKTOP_FILES_READ_ADAPTER_ID: &str = "desktop-files-user-read";
pub const DESKTOP_FILES_WRITE_ADAPTER_ID: &str = "desktop-files-user-write";
pub const DESKTOP_KNOWN_READ_ADAPTER_ID: &str = "desktop-files-known-read";
pub const DESKTOP_KNOWN_WRITE_ADAPTER_ID: &str = "desktop-files-known-write";
pub const DESKTOP_GLOBAL_POINTER_OBSERVE_ADAPTER_ID: &str = "desktop-pointer-global-observe";
pub const DESKTOP_GLOBAL_POINTER_CONTROL_ADAPTER_ID: &str = "desktop-pointer-global-control";
pub const DESKTOP_EXTERNAL_OBSERVE_ADAPTER_ID: &str = "desktop-window-external-observe";
pub const DESKTOP_EXTERNAL_CONTROL_ADAPTER_ID: &str = "desktop-window-external-control";

pub const DESKTOP_CAPABILITIES_CALL: &str = "desktop.platform.capabilities";
pub const DESKTOP_OWNED_WINDOW_SET_TITLE_CALL: &str = "desktop.window.owned.set_title";
pub const DESKTOP_OWNED_WINDOW_SET_BOUNDS_CALL: &str = "desktop.window.owned.set_bounds";
pub const DESKTOP_OWNED_WINDOW_SET_MODE_CALL: &str = "desktop.window.owned.set_mode";
pub const DESKTOP_OWNED_WINDOW_REQUEST_FOCUS_CALL: &str = "desktop.window.owned.request_focus";
pub const DESKTOP_OWNED_WINDOW_REQUEST_CLOSE_CALL: &str = "desktop.window.owned.request_close";
pub const DESKTOP_OWNED_CURSOR_SET_ICON_CALL: &str = "desktop.cursor.owned.set_icon";
pub const DESKTOP_OWNED_CURSOR_SET_VISIBLE_CALL: &str = "desktop.cursor.owned.set_visible";
pub const DESKTOP_OWNED_CURSOR_SET_POSITION_CALL: &str = "desktop.cursor.owned.set_position";
pub const DESKTOP_WINDOW_MODE_TYPE: &str = "WindowMode";
pub const DESKTOP_CURSOR_ICON_TYPE: &str = "CursorIcon";
const DESKTOP_ERROR_TYPE: &str = "DesktopError";
const PLATFORM_ERROR_TYPE: &str = "DesktopPlatformError";
const DESKTOP_RUST_PACKAGE_ID: &str = "arcweft-adapter-desktop";
pub const DESKTOP_FILES_READ_CALL: &str = "desktop.files.user.read";
pub const DESKTOP_FILES_WRITE_CALL: &str = "desktop.files.user.write";
pub const DESKTOP_KNOWN_READ_CALL: &str = "desktop.files.known.read";
pub const DESKTOP_KNOWN_WRITE_CALL: &str = "desktop.files.known.write";
pub const DESKTOP_GLOBAL_POINTER_OBSERVE_CALL: &str = "desktop.pointer.global.observe";
pub const DESKTOP_GLOBAL_POINTER_CONTROL_CALL: &str = "desktop.pointer.global.control";
pub const DESKTOP_EXTERNAL_OBSERVE_CALL: &str = "desktop.window.external.observe";
pub const DESKTOP_EXTERNAL_CONTROL_CALL: &str = "desktop.window.external.control";

pub fn desktop_platform_manifest() -> AdapterManifest {
    let effect = AdapterEffectCapability::new("desktop.platform.read");
    let manifest = fallible_manifest(
        DESKTOP_PLATFORM_ADAPTER_ID,
        "Desktop Platform Capabilities",
        PLATFORM_ERROR_TYPE,
        &effect,
    );
    declare_desktop_call(
        manifest,
        &effect,
        PLATFORM_ERROR_TYPE,
        DESKTOP_CAPABILITIES_CALL,
        signature([], AdapterTypeKind::String),
    )
}

/// Returns the complete typed callable surface for the owned-window adapter.
///
/// # Panics
///
/// Panics only if the statically declared desktop callable metadata violates
/// the adapter callable model. Such a panic is a programming error in this
/// crate rather than an error caused by project input.
pub fn desktop_owned_window_manifest() -> AdapterManifest {
    let effect = AdapterEffectCapability::new("desktop.window.owned.control");
    OWNED_CALLS.iter().copied().fold(
        fallible_manifest(
            DESKTOP_OWNED_WINDOW_ADAPTER_ID,
            "Owned Desktop Window",
            DESKTOP_ERROR_TYPE,
            &effect,
        )
        .try_with_rust_package_mount(desktop_rust_package_id(), empty_rust_mount())
        .expect("desktop Rust package mount is unique")
        .try_with_rust_manifest(&owned_window_rust_manifest())
        .expect("owned-window Rust metadata has typed callable names"),
        |manifest, (id, operation)| {
            declare_desktop_call(
                manifest,
                &effect,
                DESKTOP_ERROR_TYPE,
                id,
                operation.signature(),
            )
        },
    )
}

fn fallible_manifest(
    id: &str,
    display: &str,
    domain: &str,
    effect: &AdapterEffectCapability,
) -> AdapterManifest {
    AdapterManifest::new(id, display)
        .try_with_nominal_declaration(
            AdapterNominalDeclaration::try_new(
                adapter_nominal_path(domain),
                0,
                AdapterOpaqueTypeProducerId::try_new("arcweft.desktop.runtime")
                    .expect("desktop runtime producer is valid"),
                AdapterNominalVisibility::Public,
                domain,
            )
            .expect("the desktop error is a valid adapter-native declaration"),
        )
        .expect("each desktop adapter declares its own error type")
        .with_effect(effect.clone())
}

/// The host returns one successful payload. Source callers await a fallible
/// operation with the error owned by this exact adapter.
fn declare_desktop_call(
    manifest: AdapterManifest,
    effect: &AdapterEffectCapability,
    domain: &str,
    call: &'static str,
    signature: AdapterFunctionSignature,
) -> AdapterManifest {
    // Desktop host IDs use the same segments as their source callables.
    let path = callable_path(call.split('.'));
    let result = need_string_desktop_error(manifest.id(), domain);
    manifest
        .with_function_signature(
            path,
            overload_zero(),
            AdapterFunctionSignature::try_new(signature.groups().to_vec(), result)
                .expect("desktop call has one valid parameter group"),
            [effect.clone()],
        )
        .with_host_call(AdapterHostCall::with_signature(
            call,
            signature,
            [effect.clone()],
        ))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OwnedOperation {
    SetTitle,
    SetBounds,
    SetMode,
    RequestFocus,
    RequestClose,
    SetIcon,
    SetVisible,
    SetPosition,
}

pub(crate) const OWNED_CALLS: &[(&str, OwnedOperation)] = &[
    (
        DESKTOP_OWNED_WINDOW_SET_TITLE_CALL,
        OwnedOperation::SetTitle,
    ),
    (
        DESKTOP_OWNED_WINDOW_SET_BOUNDS_CALL,
        OwnedOperation::SetBounds,
    ),
    (DESKTOP_OWNED_WINDOW_SET_MODE_CALL, OwnedOperation::SetMode),
    (
        DESKTOP_OWNED_WINDOW_REQUEST_FOCUS_CALL,
        OwnedOperation::RequestFocus,
    ),
    (
        DESKTOP_OWNED_WINDOW_REQUEST_CLOSE_CALL,
        OwnedOperation::RequestClose,
    ),
    (DESKTOP_OWNED_CURSOR_SET_ICON_CALL, OwnedOperation::SetIcon),
    (
        DESKTOP_OWNED_CURSOR_SET_VISIBLE_CALL,
        OwnedOperation::SetVisible,
    ),
    (
        DESKTOP_OWNED_CURSOR_SET_POSITION_CALL,
        OwnedOperation::SetPosition,
    ),
];

impl OwnedOperation {
    pub(crate) fn lookup(id: &str) -> Option<Self> {
        OWNED_CALLS
            .iter()
            .find_map(|&(name, op)| (id == name).then_some(op))
    }

    fn signature(self) -> AdapterFunctionSignature {
        let result = AdapterTypeKind::String;
        match self {
            Self::SetTitle => signature([param("title", AdapterTypeKind::String)], result),
            Self::SetBounds => signature(
                [
                    param("x", AdapterTypeKind::I32),
                    param("y", AdapterTypeKind::I32),
                    param("width", AdapterTypeKind::U32),
                    param("height", AdapterTypeKind::U32),
                ],
                result,
            ),
            Self::SetMode => signature([window_mode_param()], result),
            Self::RequestFocus | Self::RequestClose => signature([], result),
            Self::SetIcon => signature([cursor_icon_param()], result),
            Self::SetVisible => signature([param("visible", AdapterTypeKind::Bool)], result),
            Self::SetPosition => signature(
                [
                    param("x", AdapterTypeKind::I32),
                    param("y", AdapterTypeKind::I32),
                ],
                result,
            ),
        }
    }
}

pub fn is_desktop_owned_window_host_call(host_call: &str) -> bool {
    OwnedOperation::lookup(host_call).is_some()
}

pub fn desktop_files_read_manifest() -> AdapterManifest {
    manifest(
        DESKTOP_FILES_READ_ADAPTER_ID,
        "User-Selected Desktop Files (Read)",
        "desktop.files.user.read",
        [DESKTOP_FILES_READ_CALL],
    )
}

pub fn desktop_files_write_manifest() -> AdapterManifest {
    manifest(
        DESKTOP_FILES_WRITE_ADAPTER_ID,
        "User-Selected Desktop Files (Write)",
        "desktop.files.user.write",
        [DESKTOP_FILES_WRITE_CALL],
    )
}

pub fn desktop_known_directory_read_manifest() -> AdapterManifest {
    manifest(
        DESKTOP_KNOWN_READ_ADAPTER_ID,
        "Host-Allowlisted Known Directories (Read Grant)",
        "desktop.files.known.read",
        [DESKTOP_KNOWN_READ_CALL],
    )
}

pub fn desktop_known_directory_write_manifest() -> AdapterManifest {
    manifest(
        DESKTOP_KNOWN_WRITE_ADAPTER_ID,
        "Host-Allowlisted Known Directories (Write Grant)",
        "desktop.files.known.write",
        [DESKTOP_KNOWN_WRITE_CALL],
    )
}

pub fn desktop_pointer_global_observe_manifest() -> AdapterManifest {
    manifest(
        DESKTOP_GLOBAL_POINTER_OBSERVE_ADAPTER_ID,
        "Global Desktop Pointer Observation",
        "desktop.pointer.global.observe",
        [DESKTOP_GLOBAL_POINTER_OBSERVE_CALL],
    )
}

pub fn desktop_pointer_global_control_manifest() -> AdapterManifest {
    manifest(
        DESKTOP_GLOBAL_POINTER_CONTROL_ADAPTER_ID,
        "Global Desktop Pointer Control",
        "desktop.pointer.global.control",
        [DESKTOP_GLOBAL_POINTER_CONTROL_CALL],
    )
}

pub fn desktop_external_observe_manifest() -> AdapterManifest {
    manifest(
        DESKTOP_EXTERNAL_OBSERVE_ADAPTER_ID,
        "External Window Observation",
        "desktop.window.external.observe",
        [DESKTOP_EXTERNAL_OBSERVE_CALL],
    )
}

pub fn desktop_external_control_manifest() -> AdapterManifest {
    manifest(
        DESKTOP_EXTERNAL_CONTROL_ADAPTER_ID,
        "External Window Control",
        "desktop.window.external.control",
        [DESKTOP_EXTERNAL_CONTROL_CALL],
    )
}

pub fn standard_desktop_manifests() -> Vec<AdapterManifest> {
    vec![
        desktop_platform_manifest(),
        desktop_owned_window_manifest(),
        desktop_files_read_manifest(),
    ]
}

pub fn all_desktop_manifests() -> Vec<AdapterManifest> {
    vec![
        desktop_platform_manifest(),
        desktop_owned_window_manifest(),
        desktop_files_read_manifest(),
        desktop_files_write_manifest(),
        desktop_known_directory_read_manifest(),
        desktop_known_directory_write_manifest(),
        desktop_pointer_global_observe_manifest(),
        desktop_pointer_global_control_manifest(),
        desktop_external_observe_manifest(),
        desktop_external_control_manifest(),
    ]
}

fn manifest<const N: usize>(
    id: &str,
    display_name: &str,
    effect_id: &str,
    host_calls: [&str; N],
) -> AdapterManifest {
    let effect = AdapterEffectCapability::new(effect_id);
    host_calls.into_iter().fold(
        AdapterManifest::new(id, display_name).with_effect(effect.clone()),
        |manifest, host_call| {
            manifest.with_host_call(AdapterHostCall::new(host_call, [effect.clone()]))
        },
    )
}

fn param(name: &'static str, ty: AdapterTypeKind) -> (&'static str, AdapterTypeKind) {
    (name, ty)
}

fn window_mode_param() -> (&'static str, AdapterTypeKind) {
    param("mode", desktop_rust_nominal(DESKTOP_WINDOW_MODE_TYPE))
}

fn cursor_icon_param() -> (&'static str, AdapterTypeKind) {
    param("icon", desktop_rust_nominal(DESKTOP_CURSOR_ICON_TYPE))
}

fn callable_path<'a>(segments: impl IntoIterator<Item = &'a str>) -> AdapterCallablePath {
    AdapterCallablePath::try_new(
        segments
            .into_iter()
            .map(|segment| AdapterCallableName::try_new(segment).expect("valid callable segment")),
    )
    .expect("desktop callable paths are non-empty")
}

fn overload_zero() -> AdapterCallableOverloadIndex {
    AdapterCallableOverloadIndex::try_from_usize(0).expect("zero overload fits")
}

fn signature<const N: usize>(
    parameters: [(&str, AdapterTypeKind); N],
    result: AdapterTypeKind,
) -> AdapterFunctionSignature {
    let parameters = parameters
        .into_iter()
        .enumerate()
        .map(|(index, (name, ty))| {
            AdapterFunctionParam::try_new(
                AdapterCallableParameterIndex::try_from_usize(index)
                    .expect("desktop parameter index fits"),
                Some(AdapterCallableName::try_new(name).expect("valid desktop parameter name")),
                ty,
                AdapterParameterPassing::PositionalOrNamed,
                AdapterParameterPresence::Required,
            )
            .expect("desktop parameter is valid")
        })
        .collect();
    AdapterFunctionSignature::try_new(
        vec![
            AdapterParameterGroup::try_new(
                AdapterCallableGroupIndex::try_from_usize(0).expect("initial group index fits"),
                parameters,
            )
            .expect("desktop initial group is valid"),
        ],
        result,
    )
    .expect("desktop signature is valid")
}

fn owned_window_rust_manifest() -> ArcweftRustManifest {
    ArcweftRustManifest::new(ArcweftRustPackage {
        id: desktop_rust_package_id(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        metadata_hash: None,
    })
    .with_type(WINDOW_MODE.declaration())
    .with_type(CURSOR_ICON.declaration())
}

/// Source order is the wire ordinal. The manifest and the decoder borrow the
/// same names, values, package identity and path.
pub(crate) struct DesktopEnum<T: 'static> {
    pub(crate) name: &'static str,
    rust_path: &'static str,
    pub(crate) cases: &'static [(&'static str, T)],
}

impl<T> DesktopEnum<T> {
    pub(crate) fn semantic_type(&self) -> arcweft_core::pattern::RuntimeSemanticTypeId {
        let mut encoder = arcweft_core::pattern::RuntimeSemanticTypeIdentityEncoder::new();
        encoder.write_rust_nominal(DESKTOP_RUST_PACKAGE_ID, [self.name].into_iter(), 0);
        encoder.finish()
    }

    fn declaration(&self) -> ArcweftRustTypeDecl {
        ArcweftRustTypeDecl {
            data_policy: None,
            path: rust_type_path(self.name),
            rust_path: self.rust_path.to_owned(),
            parameters: Vec::new(),
            kind: ArcweftRustTypeKind::Enum {
                variants: self
                    .cases
                    .iter()
                    .map(|(name, _)| ArcweftRustVariant {
                        wire_name: None,
                        discriminant: None,
                        name: (*name).to_owned(),
                        payload: ArcweftRustVariantPayload::Unit,
                    })
                    .collect(),
            },
        }
    }
}

pub(crate) const WINDOW_MODE: DesktopEnum<WindowMode> = DesktopEnum {
    name: DESKTOP_WINDOW_MODE_TYPE,
    rust_path: "arcweft_desktop_contract::WindowMode",
    cases: &[
        ("Normal", WindowMode::Normal),
        ("Minimized", WindowMode::Minimized),
        ("Maximized", WindowMode::Maximized),
        ("BorderlessFullscreen", WindowMode::BorderlessFullscreen),
        ("Fullscreen", WindowMode::Fullscreen),
    ],
};

pub(crate) const CURSOR_ICON: DesktopEnum<CursorIcon> = DesktopEnum {
    name: DESKTOP_CURSOR_ICON_TYPE,
    rust_path: "arcweft_desktop_contract::CursorIcon",
    cases: &[
        ("Default", CursorIcon::Default),
        ("Pointer", CursorIcon::Pointer),
        ("Text", CursorIcon::Text),
        ("Crosshair", CursorIcon::Crosshair),
        ("Move", CursorIcon::Move),
        ("NotAllowed", CursorIcon::NotAllowed),
        ("Wait", CursorIcon::Wait),
        ("Progress", CursorIcon::Progress),
        ("Help", CursorIcon::Help),
        ("ZoomIn", CursorIcon::ZoomIn),
        ("ZoomOut", CursorIcon::ZoomOut),
        ("Grab", CursorIcon::Grab),
        ("Grabbing", CursorIcon::Grabbing),
        ("ResizeHorizontal", CursorIcon::ResizeHorizontal),
        ("ResizeVertical", CursorIcon::ResizeVertical),
        (
            "ResizeDiagonalNorthEastSouthWest",
            CursorIcon::ResizeDiagonalNorthEastSouthWest,
        ),
        (
            "ResizeDiagonalNorthWestSouthEast",
            CursorIcon::ResizeDiagonalNorthWestSouthEast,
        ),
        ("Hidden", CursorIcon::Hidden),
    ],
};

fn need_string_desktop_error(adapter: &AdapterId, domain: &str) -> AdapterTypeKind {
    AdapterTypeKind::Need {
        item: Box::new(AdapterTypeKind::Result {
            ok: Box::new(AdapterTypeKind::String),
            error: Box::new(desktop_environment_nominal(adapter, domain)),
        }),
    }
}

fn desktop_rust_package_id() -> ArcweftRustPackageId {
    ArcweftRustPackageId::try_new(DESKTOP_RUST_PACKAGE_ID)
        .expect("desktop Rust package ID is valid")
}

pub(crate) fn rust_type_path(name: &str) -> ArcweftRustTypePath {
    ArcweftRustTypePath::try_new([ArcweftRustTypePathSegment::try_new(name)
        .expect("desktop Rust type names are valid identifiers")])
    .expect("one segment forms a desktop Rust type path")
}

fn empty_rust_mount() -> AdapterNominalPathPrefix {
    AdapterNominalPathPrefix::try_new([]).expect("empty Rust package mount is valid")
}

fn adapter_nominal_path(name: &str) -> AdapterNominalPath {
    AdapterNominalPath::try_new([AdapterNominalPathSegment::try_new(name)
        .expect("desktop nominal names are valid identifiers")])
    .expect("one segment forms a desktop nominal path")
}

fn desktop_rust_nominal(name: &str) -> AdapterTypeKind {
    let path = empty_rust_mount()
        .join(&rust_type_path(name))
        .expect("desktop Rust type path joins its package mount");
    AdapterTypeKind::Nominal {
        nominal: AdapterNominalTypeRef::try_new(
            AdapterNominalOwner::RustPackage {
                package: desktop_rust_package_id(),
            },
            path,
            [],
        )
        .expect("desktop Rust nominal reference is valid"),
    }
}

fn desktop_environment_nominal(adapter: &AdapterId, name: &str) -> AdapterTypeKind {
    AdapterTypeKind::Nominal {
        nominal: AdapterNominalTypeRef::try_new(
            AdapterNominalOwner::Environment {
                owner: AdapterEnvironmentOwnerId::for_adapter(adapter),
            },
            adapter_nominal_path(name),
            [],
        )
        .expect("desktop adapter-native nominal reference is valid"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn logical_manifests_have_unique_ids_and_host_call_owners() {
        let manifests = all_desktop_manifests();
        let ids = manifests
            .iter()
            .map(|manifest| manifest.id().as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), ids.iter().collect::<BTreeSet<_>>().len());

        let calls = manifests
            .into_iter()
            .flat_map(|manifest| {
                manifest
                    .host_calls()
                    .iter()
                    .map(|call| call.id().to_owned())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), calls.iter().collect::<BTreeSet<_>>().len());
    }

    #[test]
    fn standard_profile_excludes_non_user_selected_and_global_authority() {
        let ids = standard_desktop_manifests()
            .into_iter()
            .map(|manifest| manifest.id().as_str().to_owned())
            .collect::<BTreeSet<_>>();
        assert!(ids.contains(DESKTOP_PLATFORM_ADAPTER_ID));
        assert!(ids.contains(DESKTOP_OWNED_WINDOW_ADAPTER_ID));
        assert!(ids.contains(DESKTOP_FILES_READ_ADAPTER_ID));
        assert!(!ids.contains(DESKTOP_FILES_WRITE_ADAPTER_ID));
        assert!(!ids.contains(DESKTOP_KNOWN_READ_ADAPTER_ID));
        assert!(!ids.contains(DESKTOP_KNOWN_WRITE_ADAPTER_ID));
        assert!(!ids.contains(DESKTOP_GLOBAL_POINTER_OBSERVE_ADAPTER_ID));
        assert!(!ids.contains(DESKTOP_GLOBAL_POINTER_CONTROL_ADAPTER_ID));
        assert!(!ids.contains(DESKTOP_EXTERNAL_OBSERVE_ADAPTER_ID));
        assert!(!ids.contains(DESKTOP_EXTERNAL_CONTROL_ADAPTER_ID));
    }

    #[test]
    fn platform_capabilities_have_the_same_fallible_boundary_as_owned_window_calls() {
        let platform = desktop_platform_manifest();
        let [function] = platform.functions() else {
            panic!("one platform function")
        };
        let [host] = platform.host_calls() else {
            panic!("one platform host binding")
        };
        assert_eq!(
            function.path(),
            &callable_path(["desktop", "platform", "capabilities"])
        );
        assert_eq!(
            function.signature().return_type(),
            &need_string_desktop_error(platform.id(), PLATFORM_ERROR_TYPE)
        );
        assert_eq!(host.id(), DESKTOP_CAPABILITIES_CALL);
        assert_eq!(host.signature().return_type(), &AdapterTypeKind::String);
        assert_eq!(host.signature().groups(), function.signature().groups());
    }

    #[test]
    fn owned_window_manifest_exports_typed_source_functions_and_host_calls() {
        let manifest = desktop_owned_window_manifest();
        let set_bounds = manifest
            .functions()
            .iter()
            .find(|function| {
                function.path() == &callable_path(["desktop", "window", "owned", "set_bounds"])
            })
            .expect("set_bounds function");
        assert_eq!(set_bounds.signature().groups()[0].parameters().len(), 4);
        assert_eq!(
            set_bounds.signature().return_type(),
            &AdapterTypeKind::Need {
                item: Box::new(AdapterTypeKind::Result {
                    ok: Box::new(AdapterTypeKind::String),
                    error: Box::new(desktop_environment_nominal(
                        manifest.id(),
                        DESKTOP_ERROR_TYPE
                    )),
                }),
            }
        );

        let set_mode = manifest
            .functions()
            .iter()
            .find(|function| {
                function.path() == &callable_path(["desktop", "window", "owned", "set_mode"])
            })
            .expect("set_mode function");
        assert_eq!(
            set_mode.signature().groups()[0].parameters()[0].ty(),
            &desktop_rust_nominal(DESKTOP_WINDOW_MODE_TYPE)
        );

        let set_icon = manifest
            .functions()
            .iter()
            .find(|function| {
                function.path() == &callable_path(["desktop", "cursor", "owned", "set_icon"])
            })
            .expect("set_icon function");
        assert_eq!(
            set_icon.signature().groups()[0].parameters()[0].ty(),
            &desktop_rust_nominal(DESKTOP_CURSOR_ICON_TYPE)
        );

        let request_close = manifest
            .host_calls()
            .iter()
            .find(|call| call.id() == DESKTOP_OWNED_WINDOW_REQUEST_CLOSE_CALL)
            .expect("request_close host call");
        assert!(
            request_close.signature().groups()[0]
                .parameters()
                .is_empty()
        );
        assert_eq!(
            request_close.signature().return_type(),
            &AdapterTypeKind::String
        );

        assert!(manifest.rust_types().iter().any(|ty| {
            ty.decl().path == rust_type_path(DESKTOP_WINDOW_MODE_TYPE)
                && enum_contains(ty.decl(), ["Fullscreen", "BorderlessFullscreen"])
        }));
        assert!(manifest.rust_types().iter().any(|ty| {
            ty.decl().path == rust_type_path(DESKTOP_CURSOR_ICON_TYPE)
                && enum_contains(ty.decl(), ["Pointer", "Default"])
        }));
    }

    fn enum_contains<const N: usize>(decl: &ArcweftRustTypeDecl, expected: [&str; N]) -> bool {
        let ArcweftRustTypeKind::Enum { variants } = &decl.kind else {
            return false;
        };
        expected
            .into_iter()
            .all(|name| variants.iter().any(|variant| variant.name == name))
    }
}
