import { sendCommand } from "./debugger.ts";

const holders = new Map<number, number>();

/**
 * Turns focus emulation on for a tab until the returned release, kept on while another holder of that tab holds it.
 * @param tabId The tab.
 * @param timeoutMs Timeout of the enabling command.
 * @returns The release of this hold.
 */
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
    await sendCommand({ tabId }, "Emulation.setFocusEmulationEnabled", { enabled: false }).catch(() => undefined);
  }
}
