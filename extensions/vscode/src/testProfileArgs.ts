export const fixedTestProfiles = [
  { name: "Run Optimized", args: ["--release"] },
  { name: "Run with Guard Pages", args: ["--guard"] },
  { name: "Run with AddressSanitizer", args: ["--asan"] },
  { name: "Run with ThreadSanitizer", args: ["--tsan"] },
  { name: "Run with UndefinedBehaviorSanitizer", args: ["--ubsan"] },
] as const;

export function testProfileArgs(profile: "seed" | "fuzz", input: string): string[] | undefined {
  const value = input.trim();
  const match = /^(\d{1,20})(s?)$/.exec(value);
  if (!match) return;
  const quantity = BigInt(match[1]);
  if (quantity > 18446744073709551615n) return;
  if (profile === "seed") return match[2] ? undefined : ["--seed", value];
  return quantity > 0n ? ["--fuzz", value] : undefined;
}
