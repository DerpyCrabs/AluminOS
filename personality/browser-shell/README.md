# Native desktop shell

The shell adapter targets the current Ladybird frontend in `toolchains/cxx/current`.
The production entry migration is in progress: the current browser entry still
presents one CPU-rendered browser view. Multi-view shell lifecycle and the GPU
entry must be connected before this is an A2000 desktop deployment.
The January PageClient implementation is being replaced, not maintained as an
alternative build. Historical evidence remains in retained run artifacts and Git.

`Bindings.cpp` installs synchronous methods into one document on the Web/OS
owner. `NativeDocumentBindings` transfers the installation capability through
typed native IPC; it is checked against the exact document before installation.
The embedded frontend finishes loading first, then starts on the document's
`aluminos-native-ready` event. Saved functions reject calls from inactive
documents. Function pointers have component lifetime; arguments are call-local.

`NativeBridge.cpp` implements desktop actions and menu routing. It reads owned
`ViewMetadata` observations and admits navigation through the embedding.
History belongs to the upstream frontend, not to a DOM scan on the OS owner.
OS view IDs and upstream page IDs are distinct. Document identity retains both
namespace and local ID; menu completion and test oracles compare the full pair.
The current entry publishes metadata on title, URL, loading, navigation and
history notifications. Its metadata lock protects only copying owned values;
no JS, IPC or rendering executes under it.

Run builds and executable checks only on Mind/Spark, following `AGENTS.md`.
Current service fixtures cover native method revocation, title/URL observations,
same-document history traversal, rendering and component shutdown. These checks
do not establish physical desktop deployment, 120 FPS or video decoding.
Frontend assets and DOM tests use `python3 ui/shell-web/build.py` on a runner.
