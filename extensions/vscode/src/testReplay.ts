export interface ReplayWitnesses {
  original?: string;
  reduced?: string;
}

export interface TestReplayMode {
  release?: boolean;
  guard?: string;
  sanitizer?: string;
}

export interface TestReplay extends ReplayWitnesses {
  options: string[];
}

export type ReplayInput = "original" | "reduced";

export function recordTestReplay(witnesses: ReplayWitnesses | undefined, engine: string | undefined,
  mode: TestReplayMode): TestReplay | undefined {
  const original = replayToken(witnesses?.original);
  const reduced = replayToken(witnesses?.reduced);
  if (!original && !reduced) return;

  const options: string[] = [];
  if (engine === "vm") options.push("--engine", "vm");
  if (engine === "native" || engine === "guarded" || engine === "release") options.push("--engine", "native");
  if (mode.release) options.push("--release");
  if (mode.guard === "on") options.push("--guard");
  if (mode.guard === "underflow") options.push("--guard=underflow");
  if (mode.sanitizer === "asan" || mode.sanitizer === "tsan" || mode.sanitizer === "ubsan") {
    options.push("--" + mode.sanitizer);
  }
  return { original, reduced, options };
}

function replayToken(value: string | undefined): string | undefined {
  return typeof value === "string" && value.startsWith("bt1_") ? value : undefined;
}

export function replayTestArguments(replay: TestReplay | undefined, input: ReplayInput, trace = false): string[] | undefined {
  if (!replay) return;
  const token = trace ? replay.reduced ?? replay.original
    : input === "original" ? replay.original ?? replay.reduced : replay.reduced;
  if (token) return ["--replay", token, ...(trace ? [] : replay.options)];
}

export function replayTestCommand(replay: TestReplay | undefined, input: ReplayInput, platform: NodeJS.Platform): string | undefined {
  const args = replayTestArguments(replay, input);
  if (!args) return;
  const [flag, token, ...options] = args;
  const escaped = token.replaceAll("'", platform === "win32" ? "''" : "'\\''");
  return ["blood", "test", flag, `'${escaped}'`, ...options].join(" ");
}
