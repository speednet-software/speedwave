import { loadTokenFile } from './security.js';

/** Names of the credential files a worker reads. */
export interface CredentialFields {
  readonly required: readonly string[];
  readonly optional?: readonly string[];
}

/** Credential values by field name. */
export type Credentials = Readonly<Record<string, string>>;

/** Result of {@link readCredentials}. */
export type CredentialsRead =
  | { readonly configured: true; readonly values: Credentials }
  | { readonly configured: false; readonly missing: readonly string[] };

class CredentialsReadError extends Error {
  constructor(field: string, cause: unknown) {
    super(`Cannot read the credential file '${field}'`, { cause });
    this.name = 'CredentialsReadError';
  }
}

/**
 * Read the declared credential files.
 * @param fields - Credential file names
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
