import { TestBed } from '@angular/core/testing';
import { ChatEventCursor } from './chat-event-cursor.service';

describe('ChatEventCursor', () => {
  let cursor: ChatEventCursor;

  beforeEach(() => {
    TestBed.configureTestingModule({});
    cursor = TestBed.inject(ChatEventCursor);
  });

  it('keeps every event of a tab no cursor was seeded for', () => {
    expect(cursor.isStale('tab', 1)).toBe(false);
  });

  it('drops an event at or below the seeded number and keeps a later one', () => {
    cursor.seed('tab', 5);

    expect(cursor.isStale('tab', 4)).toBe(true);
    expect(cursor.isStale('tab', 5)).toBe(true);
    expect(cursor.isStale('tab', 6)).toBe(false);
  });

  it('keeps an event without a number', () => {
    cursor.seed('tab', 5);

    expect(cursor.isStale('tab', undefined)).toBe(false);
  });

  it('keeps the cursors of two tabs apart', () => {
    cursor.seed('a', 9);

    expect(cursor.isStale('a', 3)).toBe(true);
    expect(cursor.isStale('b', 3)).toBe(false);
  });

  it('takes the number of a later seed', () => {
    cursor.seed('tab', 5);
    cursor.seed('tab', 12);

    expect(cursor.isStale('tab', 8)).toBe(true);
    expect(cursor.isStale('tab', 13)).toBe(false);
  });

  it('forgets the cursor of a tab', () => {
    cursor.seed('tab', 5);
    cursor.forget('tab');

    expect(cursor.isStale('tab', 1)).toBe(false);
  });
});
