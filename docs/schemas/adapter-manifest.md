# Adapter Manifest Schema

Adapter manifests describe host-provided facts for one launch-profile adapter.
They are data formats, not adapter implementations. CLI, LSP, semantic checking,
verification, and runtime adapters consume the decoded manifest, while filesystem
reads and host execution stay in CLI/build/player adapter layers.

## Rust-Like Schema

```rust
pub struct AdapterManifestFile {
    pub schema_version: u32,
    pub id: String,
    pub display_name: String,
    pub symbols: Vec<AdapterSymbolFile>,
    pub methods: Vec<AdapterMethodFile>,
    pub functions: Vec<AdapterFunctionFile>,
    pub effects: Vec<String>,
    pub host_calls: Vec<AdapterHostCallFile>,
    pub tooling_docs: Vec<AdapterToolingDocFile>,
}

pub struct AdapterSymbolFile {
    pub name: String,
    pub ty: TypeLabel,
}

pub struct AdapterMethodFile {
    pub receiver: TypeLabel,
    pub name: String,
    pub return_type: TypeLabel,
    pub params: Vec<AdapterParamFile>,
}

pub struct AdapterFunctionFile {
    pub name: String,
    pub return_type: TypeLabel,
    pub params: Vec<AdapterParamFile>,
    pub effects: Vec<String>,
}

pub struct AdapterParamFile {
    pub name: String,
    pub ty: TypeLabel,
}

pub struct AdapterHostCallFile {
    pub id: String,
    pub effects: Vec<String>,
}

pub struct AdapterToolingDocFile {
    pub subject: String,
    pub docs: String,
}
```

`schema_version` is required and currently must be `1`.

## Callable namespaces and runtime receivers

An admitted external call retains both its checked callable identity and its
selected declaration linkage: registration provider, function/method/Rust-function
export key, and overload. Method keys include the semantic receiver identity.
Standard providers use the same `StandardEnvironmentId` owned by the shared
manifest model in both semantic catalogs and runtime linkage; its canonical
provider codes have one authority.
The checked identity binds the full signature and accepted catalog generation;
the linkage selects the implementation exported by that provider. Authored
aliases and display labels do not select an implementation. Native plans, AWBC,
and semantic body digests carry the same linkage. Inference dispatch accepts only
the declared function exports of the standard inference provider at overload zero.
An identically named function in another adapter does not select that backend.

Each `functions` entry owns its complete qualified callable path and parameter
signature. A namespace prefix is a lookup coordinate and contributes no runtime
receiver operand. A `symbols` entry supplies an actual injected value; a method
uses the supplied value receiver's declared type.

The standard inference adapter declares all ten `infer.*` and `conv2d.*` exports
as qualified functions over the shared dense tensor types and scalar stride or
shape parameters. Its function signatures are the sole callable inventory.
Namespace prefixes require no opaque API values or nominal API declarations.
These pure functions carry no task host-call permissions; `host_calls` describes
actual adapter requests with their own execution contracts.

## Type Labels

Type labels use Arcweft diagnostic spelling for primitive and common generic
types:

- `Unit`, `Never`, `bool`, `String`, `char`
- `i8`, `i16`, `i32`, `i64`, `i128`, `isize`
- `u8`, `u16`, `u32`, `u64`, `u128`, `usize`
- `f16`, `bf16`, `f32`, `f64`, `f128`
- the [dense matrix and tensor labels](../01-language/standard-types-and-prelude.md#dense-matrix-and-tensor-types)
- `Vec<T>`, `Seq<T>`, `Option<T>`
- any other label is treated as a named adapter/Rust type

Adapter manifests do not infer Rust APIs from source files. Project Rust/WASM
exports are provided by generated metadata admitted through schema-1
`[external-modules.<id>]` entries and selected by a profile's
`external-modules` list. Accepted public exports are then projected into the
selected adapter's semantic view.

## TOML Example

```toml
schema_version = 1
id = "custom-file"
display_name = "Custom File"
effects = ["custom.read"]

[[symbols]]
name = "custom"
ty = "CustomApi"

[[methods]]
receiver = "CustomApi"
name = "read"
return_type = "String"
params = [{ name = "path", ty = "String" }]

[[functions]]
name = "custom.read"
return_type = "String"
effects = ["custom.read"]
params = [{ name = "path", ty = "String" }]

[[host_calls]]
id = "custom.read"
effects = ["custom.read"]

[[tooling_docs]]
subject = "custom.read"
docs = "Read custom content."
```

## JSON Example

```json
{
  "schema_version": 1,
  "id": "custom-http",
  "display_name": "Custom HTTP",
  "effects": ["http.respond"],
  "host_calls": [
    {
      "id": "http.respond",
      "effects": ["http.respond"]
    }
  ],
  "tooling_docs": [
    {
      "subject": "http.respond",
      "docs": "Send a server response."
    }
  ]
}
```

## Validation Rules

- `schema_version` must match the supported schema version exactly.
- `id` is the launch-profile adapter id and must match the profile's selected
  `adapter` when the manifest is used to satisfy that profile.
- `functions.effects` and `host_calls.effects` name effect capabilities required
  by the corresponding function or runtime host call.
- `effects` grants capabilities to the selected adapter environment.
- `host_calls` are runtime permissions. A native adapter must reject requests
  whose stable host-call id is not listed in the active manifest-derived set.
- Paths, environment variables, sockets, GPU devices, and host handles are not
  stored in this manifest. They belong in launch profiles or native adapter
  configuration.
