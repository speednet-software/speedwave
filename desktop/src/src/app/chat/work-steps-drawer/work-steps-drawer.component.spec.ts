import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { Component, signal } from '@angular/core';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import type { MessageBlock } from '../../models/chat';
import { segmentBlocks, type WorkStepsGroup } from '../blocks/work-steps';
import { WorkStepsDrawerComponent } from './work-steps-drawer.component';

@Component({
  imports: [WorkStepsDrawerComponent],
  template: `<app-work-steps-drawer
    [group]="group()"
    [focusError]="focusError()"
    (closed)="closedCount = closedCount + 1"
  />`,
})
class HostComponent {
  readonly group = signal<WorkStepsGroup | null>(null);
  readonly focusError = signal(false);
  closedCount = 0;
}

const read = (id: string, status: 'done' | 'error' = 'done'): MessageBlock => ({
  type: 'tool_use',
  tool:
    status === 'done'
      ? {
          type: 'tool_use',
          tool_id: id,
          tool_name: 'Read',
          input_json: '{"file_path":"/a.ts"}',
          status,
          result: 'file body',
          result_is_error: false,
        }
      : {
          type: 'tool_use',
          tool_id: id,
          tool_name: 'Bash',
          input_json: '{"command":"make"}',
          status,
          result: 'failure text',
          result_is_error: true,
        },
});

const groupOf = (blocks: MessageBlock[], streaming = false): WorkStepsGroup => {
  const segment = segmentBlocks(1, blocks, streaming)[0];
  if (segment.kind !== 'steps') throw new Error('expected a group');
  return segment.group;
};

const q = (sel: string): HTMLElement | null => document.querySelector(sel);
const rows = (): HTMLElement[] => Array.from(document.querySelectorAll('app-tool-block'));

describe('WorkStepsDrawerComponent', () => {
  let fixture: ComponentFixture<HostComponent>;
  let host: HostComponent;

  beforeEach(async () => {
    await TestBed.configureTestingModule({ imports: [HostComponent] }).compileComponents();
    fixture = TestBed.createComponent(HostComponent);
    host = fixture.componentInstance;
  });

  afterEach(() => {
    host.group.set(null);
    flush();
    fixture.destroy();
  });

  function show(group: WorkStepsGroup | null): void {
    host.group.set(group);
    flush();
  }

  function flush(): void {
    fixture.detectChanges();
    TestBed.tick();
    fixture.detectChanges();
  }

  it('renders no drawer without a group', () => {
    show(null);
    expect(q('[data-testid="work-steps-drawer"]')).toBeNull();
  });

  it('renders the rows of the group in order', () => {
    show(groupOf([{ type: 'thinking', content: 'hm', collapsed: true }, read('a'), read('b')]));
    expect(q('[data-testid="work-steps-drawer"]')).not.toBeNull();
    expect(document.querySelectorAll('app-thinking-block')).toHaveLength(1);
    expect(rows()).toHaveLength(2);
  });

  it('appends a new step to an open drawer and keeps a manually expanded row open', () => {
    show(groupOf([read('a')], true));
    (q('app-tool-block button[aria-expanded="false"]') as HTMLElement).click();
    flush();
    expect(q('[data-testid="tool-result"]')).not.toBeNull();

    show(groupOf([read('a'), read('b')], true));
    expect(rows()).toHaveLength(2);
    expect(document.querySelectorAll('[data-testid="tool-result"]')).toHaveLength(1);
  });

  it('expands the first failed step when asked to focus the error', () => {
    host.focusError.set(true);
    show(groupOf([read('a'), read('b', 'error'), read('c', 'error')]));
    const results = document.querySelectorAll('[data-testid="tool-result"]');
    expect(results).toHaveLength(1);
    expect(results[0].textContent).toContain('failure text');
  });

  it('leaves every row collapsed when not focusing an error', () => {
    show(groupOf([read('a'), read('b', 'error')]));
    expect(document.querySelectorAll('[data-testid="tool-result"]')).toHaveLength(0);
  });

  it('asks to close from the close button', () => {
    show(groupOf([read('a')]));
    (q('[data-testid="work-steps-drawer-close"]') as HTMLElement).click();
    expect(host.closedCount).toBe(1);
  });

  it('asks to close on Escape', () => {
    show(groupOf([read('a')]));
    const drawer = q('[data-testid="work-steps-drawer"]') as HTMLElement;
    drawer.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    expect(host.closedCount).toBe(1);
  });

  it('removes the drawer when the group goes away', () => {
    show(groupOf([read('a')]));
    show(null);
    expect(q('[data-testid="work-steps-drawer"]')).toBeNull();
  });
});
