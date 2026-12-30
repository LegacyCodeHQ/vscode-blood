export const fixedTestProfiles = [
  { name: "Run Optimized", args: ["--release"] },
  { name: "Run with Guard Pages", args: ["--guard"] },
  { name: "Run with AddressSanitizer", args: ["--asan"] },
  { name: "Run with ThreadSanitizer", args: ["--tsan"] },
  { name: "Run with UndefinedBehaviorSanitizer", args: ["--ubsan"] },
] as const;

const MAX_SEED = 18446744073709551615n;

export function testProfileArgs(profile: "seed" | "seeds" | "fuzz", input: string): string[] | undefined {
  const value = input.trim();
  if (profile === "seeds") {
    const range = /^(?:(\d{1,20}):)?(\d{1,20})$/.exec(value);
    if (!range) return;
    const start = BigInt(range[1] ?? "0");
    const count = BigInt(range[2]);
    if (count === 0n || count > MAX_SEED || start + count - 1n > MAX_SEED) return;
    return ["--seeds", value];
  }
  const match = /^(\d{1,20})(s?)$/.exec(value);
  if (!match) return;
  const quantity = BigInt(match[1]);
  if (quantity > MAX_SEED) return;
  if (profile === "seed") return match[2] ? undefined : ["--seed", value];
  return quantity > 0n ? ["--fuzz", value] : undefined;
}
