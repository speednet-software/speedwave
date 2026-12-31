import { notConfiguredMessage } from './errors.js';
import { readCredentials, type CredentialFields, type Credentials } from './credentials.js';

/** Returns the current client. */
export type GetClient<C> = () => Promise<C>;

interface ClientGetterOptions<C> {
  displayName: string;
  fields: CredentialFields;
  makeClient: (credentials: Credentials) => C;
}

/** A required credential file is missing or empty. */
export class NotConfiguredError extends Error {
  /**
   * Create the error.
   * @param displayName - Service name
   */
  constructor(displayName: string) {
    super(notConfiguredMessage(displayName));
    this.name = 'NotConfiguredError';
  }
}

/**
 * Build a {@link GetClient}.
 * @param opts - Getter options
 */
export function createClientGetter<C>(opts: ClientGetterOptions<C>): GetClient<C> {
  let cached: { readonly fingerprint: string; readonly client: C } | undefined;
  return async () => {
    const read = await readCredentials(opts.fields);
    if (!read.configured) {
      cached = undefined;
      throw new NotConfiguredError(opts.displayName);
    }
    const fingerprint = JSON.stringify(Object.entries(read.values));
    if (cached?.fingerprint !== fingerprint) {
      cached = { fingerprint, client: opts.makeClient(read.values) };
    }
    return cached.client;
  };
}

/**
 * The client when configured.
 * @param getClient - Returns the current client
 */
export async function clientIfConfigured<C>(getClient: GetClient<C>): Promise<C | undefined> {
  let client: C | undefined;
  try {
    client = await getClient();
  } catch (error) {
    if (!(error instanceof NotConfiguredError)) {
      throw error;
    }
  }
  return client;
}
