import { buildTeachingMessage, type TeachingErrorParams } from '@speedwave/mcp-shared';

/** Thrown when a tool parameter is rejected; the tool layer turns it into a teaching error. */
export class InvalidParamError extends Error {
  readonly teaching: TeachingErrorParams;

  /**
   * Build the error from the teaching-error fields of the rejected parameter.
   * @param teaching - What was wrong, where a correct value comes from, and what to do next.
   */
  constructor(teaching: TeachingErrorParams) {
    super(buildTeachingMessage(teaching));
    this.teaching = teaching;
  }
}
