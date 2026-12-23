import { build } from "esbuild";
import { cp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { manifestVersion } from "./manifest-version.mjs";

const root = fileURLToPath(new URL(".", import.meta.url));

export const VARIANTS = {
  store: { channel: "store", devKey: false },
  dev: { channel: "dev", devKey: true },
};

export async function buildAll(outRoot, version) {
  const stampedVersion = version === undefined ? undefined : manifestVersion(version);
  for (const name of Object.keys(VARIANTS)) {
    await buildVariant(name, outRoot, stampedVersion);
  }
}

async function buildVariant(name, outRoot, stampedVersion) {
  const variant = VARIANTS[name];
  const outdir = resolve(outRoot, name);
  await rm(outdir, { recursive: true, force: true });
  await mkdir(outdir, { recursive: true });
  await cp(join(root, "public"), outdir, {
    recursive: true,
    filter: (source) => resolve(source) !== resolve(root, "public", "manifest.json"),
  });
  await build({
    absWorkingDir: root,
    entryPoints: { sw: "src/sw/main.ts", panel: "src/panel/main.ts" },
    outdir,
    bundle: true,
    format: "esm",
    platform: "browser",
    target: "chrome142",
    minify: false,
    sourcemap: false,
    legalComments: "none",
    charset: "utf8",
    define: { __SPEEDWAVE_CHANNEL__: JSON.stringify(variant.channel) },
    logLevel: "warning",
  });
  const manifestText = await readFile(join(root, "public", "manifest.json"), "utf8");
  if (variant.devKey || stampedVersion !== undefined) {
    const manifest = JSON.parse(manifestText);
    if (stampedVersion !== undefined) {
      manifest.version = stampedVersion;
    }
    if (variant.devKey) {
      manifest.key = (await readFile(join(root, "keys", "dev-key.pub.b64"), "utf8")).trim();
    }
    await writeFile(join(outdir, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);
  } else {
    await writeFile(join(outdir, "manifest.json"), manifestText);
  }
  return outdir;
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const outIndex = process.argv.indexOf("--out");
  const outRoot = outIndex === -1 ? join(root, "dist") : resolve(process.argv[outIndex + 1] ?? "dist");
  const versionIndex = process.argv.indexOf("--version");
  const version = versionIndex === -1 ? undefined : process.argv[versionIndex + 1] ?? "";
  await buildAll(outRoot, version);
  console.log(`built ${Object.keys(VARIANTS).join(", ")} into ${outRoot}`);
}
