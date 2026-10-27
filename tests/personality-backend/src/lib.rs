// Only production pure helpers enter host tests: never a fake Host or Frames.
#[cfg(test)]
#[path = "../../../kernel/src/personality_backend.rs"]
mod backend;
