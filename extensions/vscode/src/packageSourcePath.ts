import { isAbsolute, normalize, relative, sep } from "node:path";

const packageDigest = /^[a-f\d]{64}$/;

export function isCachedPackageSource(file: string, cache: string | undefined): boolean {
  if (!file.endsWith(".blood") || !isAbsolute(file)) return false;
  if (cache) {
    const parts = relative(cache, file).split(sep);
    return parts.length > 1 && packageDigest.test(parts[0]);
  }
  const parts = normalize(file).split(sep);
  return parts.some((part, index) => part === "v1" && parts[index + 1] === "pkgs"
    && index + 3 < parts.length && packageDigest.test(parts[index + 2]));
}
