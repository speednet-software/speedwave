import { loadTokenFile } from './security.js';

/** Credential files a worker reads from the tokens directory; each name is a file name. */
export interface CredentialFields {
  readonly required: readonly string[];
  readonly optional?: readonly string[];
}

/** Trimmed non-empty values by field name; an absent optional field has no key. */
export type Credentials = Readonly<Record<string, string>>;

/** Outcome of {@link readCredentials}: the values, or the required fields that are missing. */
export type CredentialsRead =
  | { readonly configured: true; readonly values: Credentials }
  | { readonly configured: false; readonly missing: readonly string[] };

/** A credential file exists but cannot be read; names the field, never the value. */
export class CredentialsReadError extends Error {
  /**
   * Names the unreadable file.
   * @param field - File name that could not be read
   * @param cause - The underlying read error
   */
  constructor(
    readonly field: string,
    cause: unknown
  ) {
    super(`Cannot read the credential file '${field}'`, { cause });
    this.name = 'CredentialsReadError';
  }
}

/**
 * Read the declared credential files from the tokens directory.
 * @param fields - Required and optional file names
 * @throws {CredentialsReadError} when a file exists but cannot be read
 */
export async function readCredentials(fields: CredentialFields): Promise<CredentialsRead> {
  const names = [...fields.required, ...(fields.optional ?? [])];
  const contents = await Promise.all(names.map(readField));
  const values: Record<string, string> = {};
  names.forEach((name, index) => {
    const content = contents[index];
    if (content) {
      values[name] = content;
    }
  });
  const missing = fields.required.filter((name) => !(name in values));
  return missing.length > 0 ? { configured: false, missing } : { configured: true, values };
}

async function readField(name: string): Promise<string | undefined> {
  let content: string | undefined;
  try {
    content = await loadTokenFile(name);
  } catch (error) {
    const code = (error as { cause?: NodeJS.ErrnoException }).cause?.code;
    if (code !== 'ENOENT') {
      throw new CredentialsReadError(name, error);
    }
  }
  return content;
}
