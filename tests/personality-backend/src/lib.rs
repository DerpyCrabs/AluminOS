// Only production pure helpers enter host tests: never a fake Host or Frames.
#[cfg(test)]
#[path = "../../../kernel/src/personality_backend.rs"]
mod backend;

#[cfg(test)]
#[path = "../../../kernel/src/thread_records.rs"]
mod thread_records;

#[cfg(test)]
#[path = "../../../kernel/src/thread_affinity.rs"]
mod thread_affinity;
