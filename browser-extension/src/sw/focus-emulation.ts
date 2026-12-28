import { sendCommand } from "./debugger.ts";

const holders = new Map<number, number>();
const LET_GO_TIMEOUT_MS = 1_000;

export async function emulateFocus(tabId: number, timeoutMs: number | undefined): Promise<() => Promise<void>> {
  holders.set(tabId, (holders.get(tabId) ?? 0) + 1);
  try {
    await sendCommand({ tabId }, "Emulation.setFocusEmulationEnabled", { enabled: true }, timeoutMs);
  } catch (error) {
    await letGo(tabId);
    throw error;
  }
  let held = true;
  return async () => {
    if (held) {
      held = false;
      await letGo(tabId);
    }
  };
}

async function letGo(tabId: number): Promise<void> {
  const left = (holders.get(tabId) ?? 1) - 1;
  if (left > 0) {
    holders.set(tabId, left);
  } else {
    holders.delete(tabId);
    await sendCommand({ tabId }, "Emulation.setFocusEmulationEnabled", { enabled: false }, LET_GO_TIMEOUT_MS).catch(() => undefined);
  }
}
