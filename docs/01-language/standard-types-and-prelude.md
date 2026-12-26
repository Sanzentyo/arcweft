# Standard Types and Prelude

Arcweft's default prelude is deterministic and Sans I/O. Types exposed through
the language surface should be suitable for replay, source traces, manifests,
and tooling inspection.

## Core ADT

```arcw design
Unit
Never
Option<T>
Result<T, E>
Need<T>
Progress
Duration
TickId
LogicalTime
Timeout
```

`Never` is the canonical bottom type name. The advanced alias `!` is allowed in
type position.

The standard temporal combinator is:

```arcw design
timeout<T>(source: Need<T>, after: Duration) -> Need<Result<T, Timeout>>
```

`Timeout` is the deterministic caller wait-limit value and contains the
requested `limit: Duration`. It is not producer failure or cancellation. See
[Deterministic Need timeout](../02-runtime/need-timeout.md).

## Numeric Standard Modules

The five floating-point modules share a member set. Each numeric
argument and result has the module's type unless a conversion names
a different result type. The predicates return `bool`.

| Family | Members |
|---|---|
| Constants | `pi`, `epsilon`, `nan`, `infinity`, `neg_infinity` |
| Unary operations | `abs`, `floor`, `ceil`, `round`, `trunc`, `fract`, `sqrt`, `sin`, `cos`, `tan`, `exp`, `exp2`, `ln`, `log2`, `log10` |
| Two or three arguments | `powf(x, y)`, `atan2(y, x)`, `mul_add(a, b, c)` |
| Predicates | `is_nan`, `is_infinite`, `is_finite`, `is_sign_positive`, `is_sign_negative` |
| Bit identity | `to_bits`, `from_bits` with `u16`, `u32`, `u64` or `u128` at the matching width |
| Numeric conversions | Each module offers conversions to the other four formats |

```arcw fragment flow
let root = std.f16.sqrt(4.0f16)
let scaled = std.f32.mul_add(std.f16.to_f32(root), 0.5f32, 1.0f32)
let bits: u64 = std.f64.to_bits(std.f32.to_f64(scaled))
let finite: bool = std.f64.is_finite(std.f64.from_bits(bits))
```

The [floating-point literal rules](literals-and-primitives.md) define
rounding, overflow and expected types. Backends may lower operations
directly when they preserve the VM result.

## Sequence sums

`values.sum()` accepts a numeric `Vec`, `Array`, `Slice` or `Seq`. For a
floating-point element, the accumulator and result have the element's
format. The fold starts at positive zero and adds each element in logical
order. Each addition rounds in that format. An empty collection returns
positive zero of the declared type. Integer collections retain their
`i64` accumulator and result.

```arcw fragment flow
let weights: Vec<bf16> = [1.25bf16, 2bf16]
let total: bf16 = weights.sum()
let empty: Vec<f32> = []
let zero = std.f32.to_bits(empty.sum()) == 0u32
let values: Array<f16, 3> = [2048f16, 1f16, -2048f16]
let rounded = values.sum() == 0f16
let adjacent: Vec<f128> = [1f128, std.f128.epsilon]
let precise = adjacent.sum() > 1f128
```

In the binary16 example, the sum of 2048 and 1 lies halfway between
2048 and 2050. Ties round to even, so the last addition starts at 2048.

## Dense Matrix And Tensor Types

Each dense type fixes its container and element format. Source declarations,
adapter signatures, canonical input schemas, native values and AWBC use
the same primitive type. Declaring a nominal type with that name would
give the value a different identity.

| Types | Matrix product | Matrix addition | Tensor addition |
|---|---|---|---|
| `MatrixF16`, `TensorF16` | `math.matmul_f16` | `math.matrix_add_f16` | `math.tensor_add_f16` |
| `MatrixBF16`, `TensorBF16` | `math.matmul_bf16` | `math.matrix_add_bf16` | `math.tensor_add_bf16` |
| `MatrixF128`, `TensorF128` | `math.matmul_f128` | `math.matrix_add_f128` | `math.tensor_add_f128` |
| `MatrixF32`, `TensorF32` | `math.matmul_f32` | `math.matrix_add_f32` | `math.tensor_add_f32` |
| `MatrixF64`, `TensorF64` | `math.matmul_f64` | `math.matrix_add_f64` | `math.tensor_add_f64` |

```arcw module
fn double(items: TensorF16) -> TensorF16 {
    math.tensor_add_f16(items, items)
}
```
```arcw module
fn double_bfloat(items: TensorBF16) -> TensorBF16 {
    math.tensor_add_bf16(items, items)
}
```
```arcw module
fn double_quad(items: TensorF128) -> TensorF128 {
    math.tensor_add_f128(items, items)
}
```

Matrices have exactly two dimensions. Tensors have at least one dimension;
zero-volume dimensions are allowed. Shape admission checks the dimension product
for overflow and requires the stored element count to match it. Dense constants
and saved values preserve scalar bits, including negative zero and NaN payloads.

The scalar CPU kernels for `f16`, `bf16` and `f128` preserve the selected
element type for each multiplication and addition in the matrix product.
The explicit low-level Flow option `arcw run --flow ... --value ...` accepts
`f16:0.5`, `seq/bf16:1,2`, `matrix/f128/1x2:1,2` and `tensor/f16/1x2:1,2`.
All five formats work in each position. A leading `@` forces a string.
Entry execution and View environment injection have separate inputs.

```bash
arcw run math.arcw --flow flow.matmul --value lhs=matrix/f32/4x4:1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1
arcw run math.arcw --flow flow.matmul64 --value rhs=matrix/f64/2x2:1.5,2,3.25,4.5
arcw run math.arcw --flow flow.tensor64 --value t=tensor/f64/2x2:1.5,2.25,3.75,4.5
```

The portable `wgpu` math backend is currently `f32`-only. `f64` matrix/tensor
kernels use scalar, glam 4x4, or ndarray CPU backends.

The browser adapter applies `BrowserWebGpuMathAutoPolicy` to `f32` operations.
For matrix multiplication the threshold counts `rows × shared × cols` operations.
For elementwise work it counts elements. A threshold of `None` disables the
corresponding path, including when the work count saturates on Wasm.
An enabled threshold is inclusive. Prepared buffers can be reused only when
each dimension fits. Overflow in any input or output length, or a buffer
larger than the device limits, selects the CPU fallback.

## Adapter-Contributed Tensor Ops

Forward inference uses the same dense `TensorF32` runtime value, but inference
namespaces are not part of Arcweft Core or the default prelude. A runner may
inject adapter-provided namespaces such as `conv2d` and `infer` into the
type-checking environment, and execution resolves those calls through a
runtime external-call adapter:

```arcw design
let features = conv2d.valid_f32(image, kernel, 1usize, 1usize)
let hidden = infer.relu_f32(features)
let pooled = infer.max_pool2d_f32(hidden, 2usize, 2usize, 2usize, 2usize)
let flat = infer.flatten_outer_f32(pooled)
let logits = infer.matmul_bias_add_f32(flat, dense_weight, dense_bias)
let class = infer.argmax_last_dim_f32(logits)
```

The current optional native inference adapter contributes valid NCHW/OIHW
`conv2d.valid_f32`, `infer.matmul_f32`, `infer.add_f32`,
last-dimension `infer.bias_add_f32`, fused
`infer.matmul_bias_add_f32`, `infer.relu_f32`,
`infer.max_pool2d_f32`, `infer.softmax_last_dim_f32`,
`infer.argmax_last_dim_f32`, and outer-preserving
`infer.flatten_outer_f32`. Shape validation is performed by the adapter tensor
ops and by the Rust-side inference graph builder. The parser treats these as
ordinary dotted method calls; the language checker only accepts them when an
adapter profile injects the corresponding symbols and methods.

## References and Handles

```arcw design
Id<T>
Ref<T>
Handle<T>
WeakHandle<T>
Borrow<'a, T>
Slice<'a, T>
Lease<T>
```

`Ref<T>` is a symbolic entity reference. It is not a Rust-style memory borrow.
`Borrow<'a, T>` and `Slice<'a, T>` are lifetime-bound views.

Generic type arguments, including explicit call arguments, retain their resolved
type and alias identity. They select a type instantiation and are not evaluated
as runtime values. Value-bearing type positions require a closed runtime carrier.

## String operations

The read-only String methods keep the receiver available after the call:

| Method | Result | Meaning |
|---|---|---|
| `value.trim()` | `String` | Owned text with leading and trailing Unicode whitespace removed. |
| `value.to_string()` | `String` | An owned copy of the same text. |
| `value.scalar_count()` | `usize` | The number of Unicode scalar values in the UTF-8 string. |

`scalar_count` returns zero for empty text. Combining marks and every scalar in
an emoji sequence each contribute to the count. It counts without allocating a
sequence of characters. Display-oriented text units belong to `TextCluster`;
this API does not measure rendered or grapheme clusters.

```arcw fragment flow
let text: String = "Aé🦀é"
let count: usize = text.scalar_count() // 5
let copied = text.to_string()
```

## Collections

Arcweft uses Rust-like collection names for the default surface vocabulary:

```arcw design
Vec<T>
VecDeque<T>
SmallList<T, N>
OrderedMap<K, V>
BTreeMap<K, V>
SortedMap<K, V>
OrderedSet<T>
BTreeSet<T>
SortedSet<T>
BitSet<E>
Array<T, N>
```

`Vec<T>` is the default growable ordered sequence. It preserves authored order
and is the normal target for bracket sequence literals when no fixed-size context exists.

`push(value: T)` appends an item to a writable `Vec<T>` and returns `Unit`.
`pop()` removes its last item and returns `Option<T>`, or `None` when the vector
is empty. These operations apply to `Vec<T>`; `String` and `Bytes` expose the
capacity methods described below.

`pop_front()` removes the first item from a `Vec<T>` in place and returns
`Option<T>`: an empty vector returns `None`, while a nonempty vector moves its
first item into `Some`. The receiver must be a checked writable `Vec<T>` place,
and the operation moves from the existing sequence storage.

For these `&mut self` collection methods, writable means a local value or a
direct nominal field. The `mut` marker is a distinct binding annotation and is
not required just to call the methods.

`Array<T, N>` is a fixed-length sequence. A literal such as `[a, b, c]` can be
typed as `Array<T, 3>` when the expected type requires exactly three elements.
Without an expected fixed-length type, the same literal defaults to `Vec<T>`.

```arcw fragment flow
let dynamic: Vec<i32> = [1, 2, 3]
let fixed: Array<i32, 3> = [1, 2, 3]
```

`[value; N]` is fixed-length array construction. `N` must be an integer constant.

```arcw fragment flow
let zeros: Array<i32, 4> = [0; 4]
```

Length mismatch is a verifier/type-checking diagnostic:

```arcw error flow sema.type.mismatch
let bad: Array<i32, 2> = [1, 2, 3]  // error
```

`OrderedMap` / `OrderedSet` preserve first insertion order. `BTreeMap` /
`BTreeSet` provide canonical sorted order for snapshots and replay-visible
serialization. `SortedMap` / `SortedSet` are surface aliases for the sorted
contract. `HashMap` and `HashSet` are not part of the default prelude.

`SmallList<T, N>` is a deterministic small-list abstraction. The Rust MVP keeps
it Vec-backed so the public data contract stays Sans I/O and does not promise a
specific inline-storage implementation.

## Arena, Slot, Graph, and Tree Data

Compiler, runtime, presentation, and tooling code use explicit ID-bearing data
structures instead of naked numeric indexes:

```arcw design
Arena<T>
StableArena<T>
ArenaId<T>
SlotMap<T>
GenerationalId<T>
SparseSet<T>
EntityStore<T>

Tree<T>
LayerTree<T>
SceneGraph<T>
ViewTree<T>
StableGraph<N, E>
DependencyGraph<N>
RouteGraph
```

`Arena<T>` is append-only and preserves insertion order. `StableArena<T>` has
the same surface contract but signals that IDs are suitable for save, replay,
and debug manifests. `SlotMap<T>` uses `GenerationalId<T>` so stale runtime
handles can be rejected.

`Tree<T>` is the shared deterministic parent/child shape for layer, scene, and
View trees. `StableGraph<N, E>` preserves node insertion order and explicit edge
order; `DependencyGraph<N>` is a unit-edge graph for memo, asset, and build
dependencies.

## State, Patch, and Replay Data

These types describe deterministic state deltas and replay-visible logs:

```arcw design
StatePath
Patch<T>
PatchSet<T>
Diff<T>
Versioned<T>
Snapshot<T>
StableHash
EventLog<E>
TraceLog<E>
TaskQueue<T>
EventQueue<E>
RingBuffer<T>
Signal<T>
SignalBus<T>
Stream<T, E>
```

`StatePath` is a structured dotted path. `PatchSet`, queues, and logs preserve
append order.

`RingBuffer<T>` is a bounded FIFO data structure for source/device queues. It is
still pure data: adapter crates decide whether the backing transport is shared
memory, browser events, native callbacks, or another host mechanism. `Signal<T>`
and `SignalBus<T>` model replay-visible last-value state and do not perform
notification I/O themselves.

`Stream<T,E>` is the sole asynchronous sequence descriptor. Live callbacks,
permissions, and host polling are external-capability concerns; an ordinary
capability operation returning `Stream<T,E>` exposes only the typed stream to
the language and runtime.

## Source and Tooling Data

Compiler, verifier, formatter, and LSP-facing APIs share source identity and
diagnostic data:

```arcw design
SourceRange
SourceSpan
SourceAnchor
LineIndex
Diagnostic
DiagnosticBag
SyntaxNode
AstNodeId
HirId
```

`SourceSpan` / `SourceRange` are byte-oriented source coordinates with optional
line/column positions for display. `SourceAnchor` is used in runtime traces and
error propagation. `SyntaxNode` is the lossless CST node type owned by
`arcweft-lang-syntax`; `AstNodeId` and `HirId` are stable IDs for compiler and
tooling manifests.

## Capacity

Reservable containers provide explicit capacity APIs:

```arcw fragment flow
let items = Vec<String>.with_capacity(8)
items.reserve(16)
items.shrink()
items.shrink_to(4)

let bytes = Bytes.with_capacity(4096)
bytes.shrink()
```

`shrink` is available because Arcweft source often builds temporary lists during
tooling, parsing, localization, and trace preparation.

## Memory Data Plane

Shared-memory-facing models must not store `Vec<T>`, `String`, hash maps, raw
pointers, or host handles directly. Use descriptor types instead:

```arcw design
Bytes
Blob
BlobRef
FrameArena<T>
BumpArena<T>
SharedSliceDesc
SharedSlice<T>
MemoryLease
PodSlice<T>
```

Adapters may back these descriptors with mmap, shared memory, files, or GPU
buffers, but the core data format remains Sans I/O.

## Text and Localization Data

Dialogue and presentation text use structured text data near the prelude:

```arcw design
TextKey
Localized<T>
LocaleMap<T>
RichText
TextRun
ContentApplication
RubyText
DialogueLine
LinePlan
```

`String` remains available for ordinary string values. User-facing narrative
text should prefer `TextKey`, `RichText`, and `Localized<RichText>` where
localization, ruby, reveal, or text effects matter.

## Rust Facade Namespaces

The Rust facade crate `arcweft` exposes crate-family namespaces instead of a
flat compatibility prelude:

```rust
use arcweft::core::frame::RuntimeStepInput;
use arcweft::dialogue::DialogueLine;
use arcweft::presentation::PresentationHandle;
```

Low-level crates should depend on narrow crates directly instead of importing
the facade crate.

