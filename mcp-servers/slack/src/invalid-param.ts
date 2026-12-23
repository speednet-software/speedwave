import { buildTeachingMessage, type TeachingErrorParams } from '@speedwave/mcp-shared';

/** A tool parameter was rejected. */
export class InvalidParamError extends Error {
  readonly teaching: TeachingErrorParams;

  /**
   * Create the error.
   * @param teaching - Teaching-error fields.
   */
  constructor(teaching: TeachingErrorParams) {
    super(buildTeachingMessage(teaching));
    this.teaching = teaching;
  }
}
