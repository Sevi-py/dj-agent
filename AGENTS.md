# Coding agents

When delegating work in this repository, use fast mode by default for both Claude and Codex subagents. Honor an explicit speed preference for a task.

- For Claude, set `fastMode` to `true`.
- For Codex, set `serviceTier` to `priority`.

Keep the requested model and reasoning effort. If the selected model does not offer a fast setting, say so. These preferences apply to coding work. The DJ's runtime model settings are separate.

# Verification

This is a hackathon. Keep verification fast and tied to the feature being changed.
Do not routinely run the full test suite before every push. Write tests when they
help catch meaningful feature bugs, and run only relevant tests when needed.
