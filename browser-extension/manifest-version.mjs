const RELEASE_VERSION = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:\+(0|[1-9]\d*))?$/;
const CHROME_PART_MAX = 65535;

export function manifestVersion(version) {
  const match = RELEASE_VERSION.exec(version);
  const parts = match ? match.slice(1).filter((part) => part !== undefined) : [];
  if (parts.length === 0 || parts.some((part) => Number(part) > CHROME_PART_MAX)) {
    throw new Error(`invalid extension version "${version}": expected X.Y.Z or X.Y.Z+N with no leading zeros and each part at most ${CHROME_PART_MAX}`);
  }
  return parts.join(".");
}
