import { Injectable } from '@angular/core';

/** The last event number each attached tab's snapshot holds; the one rule that drops an event the snapshot already shows. */
@Injectable({ providedIn: 'root' })
export class ChatEventCursor {
  private readonly cursors = new Map<string, number>();

  /**
   * Records the last event number a tab's snapshot includes.
   * @param tabId - Tab the snapshot belongs to.
   * @param lastSeq - `last_seq` of the tab's snapshot.
   */
  seed(tabId: string, lastSeq: number): void {
    this.cursors.set(tabId, lastSeq);
  }

  /**
   * Whether the snapshot of the tab already holds the event.
   * @param tabId - Tab the event names.
   * @param seq - Number of the event; absent on old payloads.
   */
  isStale(tabId: string, seq: number | undefined): boolean {
    const cursor = this.cursors.get(tabId);
    return seq !== undefined && cursor !== undefined && seq <= cursor;
  }

  /**
   * Drops the cursor of a closed tab.
   * @param tabId - Tab that was closed.
   */
  forget(tabId: string): void {
    this.cursors.delete(tabId);
  }
}
