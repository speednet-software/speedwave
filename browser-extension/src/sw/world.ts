import { ISOLATED_WORLD, sendCommand, type CdpTarget } from "./debugger.ts";
import { field, numberField, stringField } from "./unknown.ts";

export interface WorldNode {
  session: CdpTarget;
  frameId: string;
  node: number;
}

export class WorldRefusal extends Error {}

export async function callInWorld(
  at: WorldNode,
  functionDeclaration: string,
  argument: string[] | null,
  timeoutMs: () => number | undefined,
): Promise<unknown> {
  const world = await sendCommand(at.session, "Page.createIsolatedWorld", { frameId: at.frameId, worldName: ISOLATED_WORLD }, timeoutMs());
  const executionContextId = numberField(world, "executionContextId");
  if (executionContextId === null) {
    throw new WorldRefusal();
  }
  const resolved = await sendCommand(at.session, "DOM.resolveNode", { backendNodeId: at.node, executionContextId }, timeoutMs());
  const objectId = stringField(field(resolved, "object"), "objectId");
  if (objectId === null) {
    throw new WorldRefusal();
  }
  try {
    const answer = await sendCommand(
      at.session,
      "Runtime.callFunctionOn",
      { objectId, functionDeclaration, arguments: argument === null ? [] : [{ value: argument }], returnByValue: true },
      timeoutMs(),
    );
    if (field(answer, "exceptionDetails") !== undefined) {
      throw new WorldRefusal();
    }
    return field(field(answer, "result"), "value");
  } finally {
    await sendCommand(at.session, "Runtime.releaseObject", { objectId }).catch(() => undefined);
  }
}
