import { notConfiguredMessage } from './errors.js';
import { readCredentials, type CredentialFields, type Credentials } from './credentials.js';

/** Returns the client built from the credential files as they are now. */
export type GetClient<C> = () => Promise<C>;

/** Options for {@link createClientGetter}. */
export interface ClientGetterOptions<C> {
  displayName: string;
  fields: CredentialFields;
  makeClient: (credentials: Credentials) => C;
}

/** A required credential file is missing or empty. */
export class NotConfiguredError extends Error {
  /**
   * Names the service in the message.
   * @param displayName - Service name shown in the message
   */
  constructor(displayName: string) {
    super(notConfiguredMessage(displayName));
    this.name = 'NotConfiguredError';
  }
}

/**
 * Build a {@link GetClient} that reads the credential files on every call and builds a new
 * client only when their content changed.
 * @param opts - Service name, declared fields and the client factory
 * @throws {NotConfiguredError} from the returned function when a required file is missing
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
 * The client from `getClient`, or `undefined` when not configured.
 * @param getClient - Reads the credential files and returns the client
 * @throws {CredentialsReadError} when a credential file exists but cannot be read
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
