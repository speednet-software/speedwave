import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

function dataDir(): string {
  return process.env.SPEEDWAVE_DATA_DIR || path.join(os.homedir(), '.speedwave');
}

function settingsJsonPath(project: string): string {
  return path.join(dataDir(), 'claude-home', project, '.claude', 'settings.json');
}

function machineSettingsPath(): string {
  return path.join(dataDir(), 'settings.json');
}

function projectSettingsPath(project: string): string {
  return path.join(dataDir(), 'projects', project, 'settings.json');
}

function pastesDir(project: string): string {
  const cfg = JSON.parse(fs.readFileSync(machineSettingsPath(), 'utf8')) as {
    projects?: Array<{ name: string; dir: string }>;
  };
  const entry = cfg.projects?.find((proj) => proj.name === project);
  if (!entry) throw new Error(`project ${project} is not in ${machineSettingsPath()}`);
  return path.join(entry.dir, '.speedwave', 'pastes');
}

export function pastedFileNames(project: string): string[] {
  const dir = pastesDir(project);
  return fs.existsSync(dir) ? fs.readdirSync(dir) : [];
}

export function pastedFilePath(project: string, name: string): string {
  return path.join(pastesDir(project), name);
}

export function clearModelPinFile(project: string): void {
  const settingsPath = settingsJsonPath(project);
  if (!fs.existsSync(settingsPath)) return;
  const raw = JSON.parse(fs.readFileSync(settingsPath, 'utf8')) as Record<string, unknown>;
  if (!('model' in raw)) return;
  delete raw['model'];
  fs.writeFileSync(settingsPath, JSON.stringify(raw, null, 2));
}

/** Reads the project's settings.json `model` key (the model an account default starts), or null. */
export function readModelPin(project: string): string | null {
  const settingsPath = settingsJsonPath(project);
  if (!fs.existsSync(settingsPath)) return null;
  const raw = JSON.parse(fs.readFileSync(settingsPath, 'utf8')) as Record<string, unknown>;
  const model = raw['model'];
  return typeof model === 'string' ? model : null;
}

export function clearEffortPinFile(project: string): void {
  const settingsPath = projectSettingsPath(project);
  if (!fs.existsSync(settingsPath)) return;
  const raw = JSON.parse(fs.readFileSync(settingsPath, 'utf8')) as Record<string, unknown>;
  if (!('effort_pin' in raw)) return;
  delete raw['effort_pin'];
  fs.writeFileSync(settingsPath, JSON.stringify(raw, null, 2));
}
