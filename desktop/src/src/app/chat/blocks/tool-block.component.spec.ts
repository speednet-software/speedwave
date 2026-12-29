import { describe, it, expect, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { ToolBlockComponent } from './tool-block.component';
import { LoggerService } from '../../services/logger.service';
import { makeMockLogger } from '../../testing/mock-logger';
import type { NormalizedToolInput, ToolUseBlock } from '../../models/chat';
import type { AgentView } from '../agents/agents';
import {
  NO_WORKFLOW_RUNS,
  foldWorkflows,
  withWorkflowProgress,
  withWorkflowStatus,
  type WorkflowView,
} from '../agents/workflows';
import type { WorkflowAgent, WorkflowPhase } from '../../models/chat';

describe('ToolBlockComponent', () => {
  let component: ToolBlockComponent;
  let fixture: ComponentFixture<ToolBlockComponent>;

  /** Unique-id seed per test run. */
  let toolIdCounter = 0;

  /**
   * Creates a ToolUseBlock for testing — defaults to 'done' status.
   * @param overrides - Fields to override in the default block.
   */
  function makeTool(overrides: Record<string, unknown> = {}): ToolUseBlock {
    const id = `t${++toolIdCounter}`;
    const input: NormalizedToolInput = (overrides['input'] as NormalizedToolInput | undefined) ?? {
      kind: 'read',
      file_path: '/src/main.rs',
    };
    const base = {
      type: 'tool_use' as const,
      tool_id: id,
      tool_name: 'Read',
      tool_kind: input.kind,
      input,
    };
    if (overrides['status'] === 'running') {
      return { ...base, status: 'running', ...overrides } as ToolUseBlock;
    }
    if (overrides['status'] === 'error' || overrides['result_is_error'] === true) {
      return {
        ...base,
        status: 'error',
        result: (overrides['result'] as string) ?? '',
        result_is_error: true,
        ...overrides,
      } as ToolUseBlock;
    }
    return {
      ...base,
      status: 'done',
      result: (overrides['result'] as string) ?? '',
      result_is_error: false,
      ...overrides,
    } as ToolUseBlock;
  }

  let mockLogger: ReturnType<typeof makeMockLogger>;

  beforeEach(async () => {
    mockLogger = makeMockLogger();
    await TestBed.configureTestingModule({
      imports: [ToolBlockComponent],
      providers: [{ provide: LoggerService, useValue: mockLogger }],
    }).compileComponents();

    fixture = TestBed.createComponent(ToolBlockComponent);
    component = fixture.componentInstance;
  });

  function setTool(t: ToolUseBlock): void {
    fixture.componentRef.setInput('tool', t);
  }

  describe('header rendering', () => {
    it('renders tool name in the header', () => {
      setTool(makeTool());
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="tool-name"]')?.textContent).toBe('Read');
    });

    it('renders the done glyph for successful tools', () => {
      setTool(makeTool({ status: 'done' }));
      fixture.detectChanges();

      expect(
        fixture.nativeElement.querySelector('[data-testid="tool-status"]')?.textContent?.trim()
      ).toBe('✓');
    });

    it('renders an inline SVG circle spinner for in-flight tools', () => {
      setTool(makeTool({ status: 'running' }));
      fixture.detectChanges();

      const status = fixture.nativeElement.querySelector('[data-testid="tool-status"]');
      expect(status?.tagName.toLowerCase()).toBe('svg');
      expect(status?.classList.contains('spin-svg')).toBe(true);
      const circle = status?.querySelector('circle');
      expect(circle).not.toBeNull();
      expect(circle?.classList.contains('spin-circle')).toBe(true);
    });

    it('renders the error glyph for failed tools', () => {
      setTool(makeTool({ status: 'error', result: 'boom', result_is_error: true }));
      fixture.detectChanges();

      expect(
        fixture.nativeElement.querySelector('[data-testid="tool-status"]')?.textContent?.trim()
      ).toBe('✗');
    });

    it('renders a stopped glyph when the error result mentions "stopped"', () => {
      setTool(
        makeTool({
          status: 'error',
          result: 'Stopped by user',
          result_is_error: true,
        })
      );
      fixture.detectChanges();

      expect(
        fixture.nativeElement.querySelector('[data-testid="tool-status"]')?.textContent?.trim()
      ).toBe('⊘');
    });

    it('uses a gray timeline rail when stopped (overrides the error red)', () => {
      setTool(
        makeTool({
          status: 'error',
          result: 'Stopped by user',
          result_is_error: true,
        })
      );
      fixture.detectChanges();

      const region = fixture.nativeElement.querySelector('[role="region"]') as HTMLElement | null;
      expect(region?.className).toContain('border-[var(--ink-mute)]/50');
      expect(region?.className).not.toContain('red');
    });

    it('renders an inline summary for the tool', () => {
      setTool(makeTool());
      fixture.detectChanges();

      const summary = fixture.nativeElement.querySelector(
        '[data-testid="tool-summary"]'
      ) as HTMLElement | null;
      expect(summary?.textContent?.trim()).toBe('/src/main.rs');
    });

    it('renders the running meta label while running', () => {
      setTool(makeTool({ status: 'running' }));
      fixture.detectChanges();
      expect(
        fixture.nativeElement.querySelector('[data-testid="tool-meta"]')?.textContent?.trim()
      ).toBe('running');
    });

    it('hides the meta label when not running or stopped', () => {
      setTool(makeTool({ status: 'done' }));
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="tool-meta"]')).toBeNull();
    });
  });

  describe('collapse default', () => {
    it('collapses running tools by default', () => {
      setTool(makeTool({ status: 'running' }));
      fixture.detectChanges();
      expect(
        (fixture.nativeElement as HTMLElement).querySelector('[data-testid="tool-body"]')
      ).toBeNull();
    });

    it('collapses done tools by default', () => {
      setTool(makeTool({ status: 'done' }));
      fixture.detectChanges();
      expect(
        (fixture.nativeElement as HTMLElement).querySelector('[data-testid="tool-body"]')
      ).toBeNull();
    });

    it('collapses error tools by default', () => {
      setTool(makeTool({ status: 'error', result: 'boom', result_is_error: true }));
      fixture.detectChanges();
      expect(
        (fixture.nativeElement as HTMLElement).querySelector('[data-testid="tool-body"]')
      ).toBeNull();
    });

    it('starts expanded when collapsedDefault is false, and a toggle still collapses it', () => {
      setTool(makeTool({ status: 'done' }));
      fixture.componentRef.setInput('collapsedDefault', false);
      fixture.detectChanges();
      const body = (): Element | null =>
        (fixture.nativeElement as HTMLElement).querySelector('[data-testid="tool-body"]');
      expect(body()).not.toBeNull();

      component.toggleCollapsed();
      fixture.detectChanges();
      expect(body()).toBeNull();
    });
  });

  describe('per-tool body templates', () => {
    it('renders bash terminal output when expanded', () => {
      setTool(makeTool({ tool_name: 'Bash', input: { kind: 'bash', command: 'ls -la' } }));
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="terminal-output"]')?.textContent).toContain(
        '$ ls -la'
      );
    });

    it('renders the file path for Read', () => {
      setTool(makeTool());
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="file-path"]')?.textContent?.trim()).toBe(
        '/src/main.rs'
      );
    });

    it('renders diff-view for Edit', () => {
      setTool(
        makeTool({
          tool_name: 'Edit',
          input: { kind: 'edit', file_path: '/a.ts', old_string: 'foo', new_string: 'bar' },
        })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('app-diff-view')).not.toBeNull();
      expect(el.querySelectorAll('[data-testid="diff-add"]').length).toBeGreaterThan(0);
      expect(el.querySelectorAll('[data-testid="diff-remove"]').length).toBeGreaterThan(0);
    });

    it('renders diff-view for Write with empty old_string (all additions)', () => {
      setTool(
        makeTool({
          tool_name: 'Write',
          input: { kind: 'write', file_path: '/x.ts', content: 'hello\nworld' },
        })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('app-diff-view')).not.toBeNull();
      expect(el.querySelectorAll('[data-testid="diff-add"]').length).toBe(2);
      expect(el.querySelectorAll('[data-testid="diff-remove"]').length).toBe(0);
    });

    it('renders TodoWrite checklist with one item per todo', () => {
      setTool(
        makeTool({
          tool_name: 'TodoWrite',
          input: {
            kind: 'todo_write',
            todos: [
              { content: 'first', status: 'completed' },
              { content: 'second', status: 'in_progress', activeForm: 'second-active' },
              { content: 'third', status: 'pending' },
            ],
          },
        })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      const list = el.querySelector('[data-testid="todo-list"]');
      expect(list).not.toBeNull();
      const items = list?.querySelectorAll('li') ?? [];
      expect(items.length).toBe(3);
      expect(items[0].textContent).toContain('first');
      expect(items[1].textContent).toContain('second-active');
      expect(items[2].textContent).toContain('third');
    });

    it('renders Glob pattern', () => {
      setTool(
        makeTool({ tool_name: 'Glob', input: { kind: 'glob', pattern: '**/*.ts', path: 'src' } })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="pattern"]')?.textContent?.trim()).toBe('**/*.ts');
    });

    it('renders Grep with include filter', () => {
      setTool(
        makeTool({ tool_name: 'Grep', input: { kind: 'grep', pattern: 'TODO', include: '*.rs' } })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="pattern"]')?.textContent?.trim()).toBe('TODO');
      expect(el.textContent).toContain('*.rs');
    });

    it('renders WebSearch query', () => {
      setTool(
        makeTool({ tool_name: 'WebSearch', input: { kind: 'web_search', query: 'lima vm' } })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="query"]')?.textContent?.trim()).toBe('lima vm');
    });

    it('renders WebFetch url', () => {
      setTool(
        makeTool({
          tool_name: 'WebFetch',
          input: { kind: 'web_fetch', url: 'https://example.com' },
        })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="url"]')?.textContent?.trim()).toBe(
        'https://example.com'
      );
    });

    it('renders Agent description', () => {
      setTool(
        makeTool({
          tool_name: 'Agent',
          input: { kind: 'agent', description: 'explore the code' },
        })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="agent-description"]')?.textContent?.trim()).toBe(
        'explore the code'
      );
    });

    describe('Workflow', () => {
      function openWorkflow(input: NormalizedToolInput, extra: Record<string, unknown> = {}) {
        setTool(makeTool({ tool_name: 'Workflow', input, ...extra }));
        fixture.detectChanges();
        component.toggleCollapsed();
        fixture.detectChanges();
        return fixture.nativeElement as HTMLElement;
      }

      it('shows name in the header and args as a list', () => {
        const el = openWorkflow({
          kind: 'workflow',
          title: 'release',
          description: 'Ship it',
          args: [
            { key: 'env', value: 'prod' },
            { key: 'retries', value: '3' },
          ],
        });
        expect(el.querySelector('[data-testid="tool-summary"]')?.textContent?.trim()).toBe(
          'release'
        );
        expect(el.querySelector('[data-testid="workflow-description"]')?.textContent).toContain(
          'Ship it'
        );
        const items = Array.from(el.querySelectorAll('[data-testid="workflow-arg"]')).map((e) =>
          e.textContent?.replace(/\s+/g, ' ').trim()
        );
        expect(items).toEqual(['env: prod', 'retries: 3']);
      });

      it('takes the header from meta in the script and collapses the script', () => {
        const el = openWorkflow({
          kind: 'workflow',
          title: 'from-meta',
          args: [],
          script: "export const meta = { name: 'from-meta' }\nrun()",
        });
        expect(el.querySelector('[data-testid="tool-summary"]')?.textContent?.trim()).toBe(
          'from-meta'
        );
        const details = el.querySelector('[data-testid="workflow-script"]') as HTMLDetailsElement;
        expect(details.tagName).toBe('DETAILS');
        expect(details.open).toBe(false);
        expect(details.textContent).toContain('run()');
      });

      it('uses the literal workflow header without a name or meta', () => {
        const el = openWorkflow({
          kind: 'workflow',
          title: 'workflow',
          args: [],
          scriptPath: 'wf/a.js',
        });
        expect(el.querySelector('[data-testid="tool-summary"]')?.textContent?.trim()).toBe(
          'workflow'
        );
        expect(el.querySelector('[data-testid="workflow-script-path"]')?.textContent).toContain(
          'wf/a.js'
        );
      });

      it('shows the result text', () => {
        const el = openWorkflow(
          { kind: 'workflow', title: 'release', args: [] },
          { result: 'started task t-1' }
        );
        expect(el.querySelector('[data-testid="result-content"]')?.textContent).toContain(
          'started task t-1'
        );
      });

      it('renders the generic block for an unknown input shape', () => {
        const el = openWorkflow({ kind: 'generic', raw_json: '{"other":"shape"}' });
        expect(el.querySelector('[data-testid="code-block"]')?.textContent).toContain(
          '{"other":"shape"}'
        );
        expect(el.querySelector('[data-testid="tool-summary"]')).toBeNull();
      });
    });

    it('falls back to generic code-block for unknown tools', () => {
      setTool(
        makeTool({
          tool_name: 'CustomTool',
          input: { kind: 'generic', raw_json: '{"custom":"data"}' },
        })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="code-block"]')?.textContent).toContain(
        '{"custom":"data"}'
      );
    });

    it('falls back to generic on malformed JSON without throwing', () => {
      setTool(
        makeTool({ tool_name: 'Bash', input: { kind: 'generic', raw_json: '{not valid json' } })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="code-block"]')?.textContent).toContain(
        '{not valid json'
      );
    });

    it('tolerates a read input without a path', () => {
      setTool(makeTool({ tool_name: 'Read', input: { kind: 'read', file_path: '' } }));
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      const path = el.querySelector('[data-testid="file-path"]');
      expect(path).not.toBeNull();
      expect(path?.textContent?.trim()).toBe('');
    });
  });

  describe('result rendering', () => {
    it('shows result content for successful tools', () => {
      setTool(makeTool({ result: 'file contents here', result_is_error: false }));
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="result-content"]')?.textContent).toBe(
        'file contents here'
      );
      expect(el.querySelector('[data-testid="result-label"]')?.textContent?.trim()).toBe('Result');
    });

    it('shows error result with error styling and label', () => {
      setTool(
        makeTool({
          status: 'error',
          result: 'command not found',
          result_is_error: true,
        })
      );
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      const result = el.querySelector('[data-testid="tool-result"]');
      expect(result?.getAttribute('data-error')).toBe('true');
      expect(el.querySelector('[data-testid="result-label"]')?.textContent?.trim()).toBe('Error');
    });

    it('hides the result block while the tool is running', () => {
      setTool(makeTool({ status: 'running' }));
      fixture.detectChanges();
      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="tool-result"]')).toBeNull();
    });

    it('hides the result block when there is no result string', () => {
      setTool(makeTool({ result: '' }));
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="tool-result"]')).toBeNull();
    });
  });

  describe('ARIA and keyboard', () => {
    it('wires role=region and aria-labelledby/aria-controls/aria-expanded', () => {
      setTool(makeTool({ status: 'running' }));
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();

      const region = fixture.nativeElement.querySelector('[role="region"]') as HTMLElement | null;
      expect(region).not.toBeNull();
      const labelled = region?.getAttribute('aria-labelledby');
      const header = fixture.nativeElement.querySelector(`#${labelled}`) as HTMLElement | null;
      expect(header).not.toBeNull();
      expect(header?.getAttribute('aria-expanded')).toBe('true');

      const controls = header?.getAttribute('aria-controls');
      expect(controls).toBeTruthy();
      expect(fixture.nativeElement.querySelector(`#${controls}`)).not.toBeNull();
    });

    it('flips aria-expanded on toggle', () => {
      setTool(makeTool({ status: 'done' }));
      fixture.detectChanges();

      const header = fixture.nativeElement.querySelector('[aria-expanded]') as HTMLElement | null;
      expect(header?.getAttribute('aria-expanded')).toBe('false');

      component.toggleCollapsed();
      fixture.detectChanges();

      const after = fixture.nativeElement.querySelector('[aria-expanded]') as HTMLElement | null;
      expect(after?.getAttribute('aria-expanded')).toBe('true');
    });

    it('uses a <button> for the header (keyboard-operable by default)', () => {
      setTool(makeTool());
      fixture.detectChanges();
      const header = fixture.nativeElement.querySelector('[aria-expanded]') as HTMLElement | null;
      expect(header?.tagName).toBe('BUTTON');
    });

    it('toggles when the header button is activated (Enter/Space dispatch click)', () => {
      setTool(makeTool({ status: 'done' }));
      fixture.detectChanges();

      const header = fixture.nativeElement.querySelector(
        '[aria-expanded]'
      ) as HTMLButtonElement | null;
      expect(header?.tagName).toBe('BUTTON');
      const before = component.isCollapsed();
      header?.click();
      fixture.detectChanges();

      expect(component.isCollapsed()).not.toBe(before);
    });
  });

  describe('status transitions', () => {
    it('applies amber border while running', () => {
      setTool(makeTool({ status: 'running' }));
      fixture.detectChanges();
      const region = fixture.nativeElement.querySelector('[role="region"]') as HTMLElement | null;
      expect(region?.className).toContain('border-[var(--amber)]/50');
    });

    it('applies green border when done', () => {
      setTool(makeTool({ status: 'done' }));
      fixture.detectChanges();
      const region = fixture.nativeElement.querySelector('[role="region"]') as HTMLElement | null;
      expect(region?.className).toContain('border-[var(--green)]/50');
    });

    it('applies red border when error', () => {
      setTool(makeTool({ status: 'error', result: 'x', result_is_error: true }));
      fixture.detectChanges();
      const region = fixture.nativeElement.querySelector('[role="region"]') as HTMLElement | null;
      expect(region?.className).toContain('border-red-500/50');
    });

    it('applies opacity-70 on the interrupted/stopped state', () => {
      setTool(makeTool({ status: 'error', result: 'Interrupted', result_is_error: true }));
      fixture.detectChanges();
      const region = fixture.nativeElement.querySelector('[role="region"]') as HTMLElement | null;
      expect(region?.className).toContain('opacity-70');
    });
  });

  describe('toggleCollapsed', () => {
    it('never mutates the input tool object', () => {
      const tool = makeTool();
      const snapshot = { ...tool };
      setTool(tool);
      fixture.detectChanges();

      component.toggleCollapsed();

      expect(tool).toEqual(snapshot);
    });

    it('toggles the collapsed state on each call', () => {
      setTool(makeTool({ status: 'done' }));
      fixture.detectChanges();
      expect(component.isCollapsed()).toBe(true);

      component.toggleCollapsed();
      expect(component.isCollapsed()).toBe(false);

      component.toggleCollapsed();
      expect(component.isCollapsed()).toBe(true);
    });
  });

  describe('normalized input', () => {
    it('returns a stable reference until the input changes', () => {
      setTool(makeTool());
      const first = component.normalized();
      const second = component.normalized();
      expect(first).toBe(second);
    });

    it('follows the input of the block', () => {
      setTool(makeTool({ input: { kind: 'read', file_path: '/a.ts' } }));
      const first = component.normalized();

      setTool({ ...component.tool(), input: { kind: 'read', file_path: '/b.ts' } });
      const second = component.normalized();

      expect(first).not.toBe(second);
      expect(second).toEqual({ kind: 'read', file_path: '/b.ts' });
    });

    it('keeps the normalized reference when the block is rebuilt with equal fields', () => {
      const tool = makeTool();
      setTool(tool);
      const first = component.normalized();
      setTool({ ...tool });
      expect(component.normalized()).toBe(first);
    });

    it('re-setting an unparseable done block with fresh objects never logs', () => {
      const tool = makeTool({
        status: 'done',
        tool_name: 'SendMessage',
        input: { kind: 'generic', raw_json: '{"to": "ab97"' },
      });
      for (let i = 0; i < 25; i += 1) {
        setTool({ ...tool });
        expect(component.normalized()).toEqual({ kind: 'generic', raw_json: '{"to": "ab97"' });
      }
      expect(mockLogger.warn).not.toHaveBeenCalled();
      expect(mockLogger.error).not.toHaveBeenCalled();
    });
  });

  describe('headerSummary', () => {
    it('uses file_path for read/write/edit', () => {
      setTool(
        makeTool({ tool_name: 'Write', input: { kind: 'write', file_path: '/x.ts', content: 'c' } })
      );
      expect(component.headerSummary()).toBe('/x.ts');

      setTool(
        makeTool({
          tool_name: 'Edit',
          input: { kind: 'edit', file_path: '/y.ts', old_string: 'a', new_string: 'b' },
        })
      );
      expect(component.headerSummary()).toBe('/y.ts');
    });

    it('uses pattern for glob/grep', () => {
      setTool(makeTool({ tool_name: 'Glob', input: { kind: 'glob', pattern: '**/*.ts' } }));
      expect(component.headerSummary()).toBe('**/*.ts');

      setTool(makeTool({ tool_name: 'Grep', input: { kind: 'grep', pattern: 'foo' } }));
      expect(component.headerSummary()).toBe('foo');
    });

    it('prefixes bash commands with $', () => {
      setTool(makeTool({ tool_name: 'Bash', input: { kind: 'bash', command: 'ls -la' } }));
      expect(component.headerSummary()).toBe('$ ls -la');
    });

    it('reports todo count (singular)', () => {
      setTool(
        makeTool({
          tool_name: 'TodoWrite',
          input: { kind: 'todo_write', todos: [{ content: 'a', status: 'pending' }] },
        })
      );
      expect(component.headerSummary()).toBe('1 task');
    });

    it('reports todo count (plural)', () => {
      setTool(
        makeTool({
          tool_name: 'TodoWrite',
          input: {
            kind: 'todo_write',
            todos: [
              { content: 'a', status: 'pending' },
              { content: 'b', status: 'pending' },
            ],
          },
        })
      );
      expect(component.headerSummary()).toBe('2 tasks');
    });

    it('returns an empty string for generic (unknown) tools', () => {
      setTool(makeTool({ tool_name: 'Unknown', input: { kind: 'generic', raw_json: '{}' } }));
      expect(component.headerSummary()).toBe('');
    });

    it('shows the subject of a TaskCreate row', () => {
      setTool(
        makeTool({
          tool_name: 'TaskCreate',
          input: { kind: 'task_create', subject: 'Write the fold', description: '' },
        })
      );
      expect(component.headerSummary()).toBe('Write the fold');
    });

    it('shows the id and new status of a TaskUpdate row', () => {
      setTool(
        makeTool({
          tool_name: 'TaskUpdate',
          input: { kind: 'task_update', task_id: '3', status: 'completed' },
        })
      );
      expect(component.headerSummary()).toBe('#3 → completed');
    });

    it('shows the id and new subject of a TaskUpdate row without a status', () => {
      setTool(
        makeTool({
          tool_name: 'TaskUpdate',
          input: { kind: 'task_update', task_id: '3', subject: 'Ship' },
        })
      );
      expect(component.headerSummary()).toBe('#3 → Ship');
    });

    it('shows the id of a TaskGet row and nothing for TaskList', () => {
      setTool(makeTool({ tool_name: 'TaskGet', input: { kind: 'task_get', task_id: '2' } }));
      expect(component.headerSummary()).toBe('#2');

      setTool(makeTool({ tool_name: 'TaskList', input: { kind: 'task_list' } }));
      expect(component.headerSummary()).toBe('');
    });
  });

  describe('task tool body', () => {
    it('shows a TaskCreate description instead of raw JSON', () => {
      setTool(
        makeTool({
          tool_name: 'TaskCreate',
          input: {
            kind: 'task_create',
            subject: 'Write the fold',
            description: 'Pure function over tool calls',
          },
        })
      );
      component.toggleCollapsed();
      fixture.detectChanges();
      const el = fixture.nativeElement as HTMLElement;
      expect(el.querySelector('[data-testid="task-description"]')?.textContent?.trim()).toBe(
        'Pure function over tool calls'
      );
      expect(el.querySelector('[data-testid="code-block"]')).toBeNull();
    });

    it('renders no raw JSON for TaskUpdate, TaskList and TaskGet', () => {
      const inputs: [string, NormalizedToolInput][] = [
        ['TaskUpdate', { kind: 'task_update', task_id: '1', status: 'completed' }],
        ['TaskList', { kind: 'task_list' }],
        ['TaskGet', { kind: 'task_get', task_id: '1' }],
      ];
      for (const [tool_name, input] of inputs) {
        setTool(makeTool({ tool_id: tool_name, tool_name, input }));
        component.toggleCollapsed();
        fixture.detectChanges();
        const el = fixture.nativeElement as HTMLElement;
        expect(el.querySelector('[data-testid="code-block"]'), tool_name).toBeNull();
      }
    });
  });
  describe('subagent', () => {
    function view(overrides: Partial<AgentView> = {}): AgentView {
      return {
        id: 'a1',
        label: 'Explore code',
        type: 'Explore',
        background: false,
        status: 'running',
        toolCount: 2,
        lastActivity: 'Bash $ make test',
        result: null,
        ...overrides,
      };
    }

    function open(
      tool: Record<string, unknown>,
      agent: AgentView | null,
      collapsed = false
    ): HTMLElement {
      setTool(
        makeTool({
          tool_name: 'Agent',
          input: { kind: 'agent', description: 'Explore code', subagent_type: 'Explore' },
          ...tool,
        })
      );
      fixture.componentRef.setInput('agent', agent);
      fixture.detectChanges();
      if (!collapsed) component.toggleCollapsed();
      fixture.detectChanges();
      return fixture.nativeElement as HTMLElement;
    }

    function q(el: HTMLElement, id: string): string | undefined {
      return el.querySelector(`[data-testid="${id}"]`)?.textContent?.replace(/\s+/g, ' ').trim();
    }

    it('shows a badge, the type and the label in the header, for Agent and for Task', () => {
      for (const tool_name of ['Agent', 'Task']) {
        const el = open({ tool_name, status: 'running' }, view(), true);
        expect(q(el, 'tool-name'), tool_name).toBe('Agent');
        expect(q(el, 'agent-type'), tool_name).toBe('Explore');
        expect(q(el, 'tool-summary'), tool_name).toBe('Explore code');
        expect(el.querySelector('[data-testid="code-block"]'), tool_name).toBeNull();
      }
    });

    it('shows the tool count and the status in the header', () => {
      const el = open({ status: 'running' }, view(), true);
      expect(q(el, 'tool-meta')).toBe('2 tools · running');
      expect(el.querySelector('app-spin-icon')).not.toBeNull();
    });

    it('keeps a background agent running after its launch result', () => {
      const el = open(
        { status: 'done', result: 'Async agent launched' },
        view({ background: true }),
        true
      );
      expect(q(el, 'tool-meta')).toBe('2 tools · running');
      expect(el.querySelector('app-spin-icon')).not.toBeNull();
    });

    it('shows the final status of the agent over the state of the call', () => {
      const done = open({ status: 'done', result: 'r' }, view({ status: 'completed' }), true);
      expect(q(done, 'tool-status')).toBe('✓');
      expect(q(done, 'tool-meta')).toBe('2 tools · done');
      const failed = open({ status: 'done', result: 'r' }, view({ status: 'error' }), true);
      expect(q(failed, 'tool-status')).toBe('✗');
      const stopped = open({ status: 'done', result: 'r' }, view({ status: 'stopped' }), true);
      expect(q(stopped, 'tool-status')).toBe('⊘');
    });

    it('lists the status, the tool count and the last activity when expanded', () => {
      const el = open({ status: 'running' }, view({ background: true }));
      expect(q(el, 'agent-description')).toBe('Explore code');
      expect(q(el, 'agent-status')).toBe('running');
      expect(q(el, 'agent-tool-count')).toBe('2 tools');
      expect(q(el, 'agent-background')).toBe('background');
      expect(q(el, 'agent-last-activity')).toBe('Bash $ make test');
    });

    it('shows the result of the agent once it finished, not the launch result', () => {
      const el = open(
        { status: 'done', result: 'Async agent launched' },
        view({ status: 'completed', result: 'all quiet' })
      );
      expect(q(el, 'result-content')).toBe('all quiet');
    });

    it('shows no result while the agent runs', () => {
      const el = open(
        { status: 'done', result: 'Async agent launched' },
        view({ background: true })
      );
      expect(el.querySelector('[data-testid="tool-result"]')).toBeNull();
    });

    it('renders an agent call without a session view from the call alone', () => {
      const el = open({ status: 'done', result: 'report' }, null);
      expect(q(el, 'tool-name')).toBe('Agent');
      expect(q(el, 'tool-meta')).toBeUndefined();
      expect(q(el, 'result-content')).toBe('report');
      expect(el.querySelector('[data-testid="agent-facts"]')).toBeNull();
    });
  });
  describe('workflow progress', () => {
    const PHASES: WorkflowPhase[] = [
      { index: 1, title: 'Prepare' },
      { index: 2, title: 'Finish' },
    ];
    const AGENTS: WorkflowAgent[] = [
      {
        label: 'agent-a',
        phase_index: 1,
        state: 'completed',
        last_tool_name: 'Bash',
        last_tool_summary: 'echo REC-WFA-ok',
        tool_calls: 1,
        duration_ms: 8157,
        result_preview: 'agent done',
      },
      {
        label: 'agent-b',
        phase_index: 1,
        state: 'completed',
        last_tool_name: 'Bash',
        last_tool_summary: 'echo REC-WFB-ok',
        tool_calls: 1,
        duration_ms: 8085,
        result_preview: 'agent done',
      },
      { label: 'agent-c', phase_index: 2, state: 'error', tool_calls: 0, duration_ms: 23 },
    ];

    function workflowView(
      status: Parameters<typeof withWorkflowStatus>[2],
      agents: WorkflowAgent[] = AGENTS
    ): WorkflowView {
      const runs = withWorkflowStatus(
        withWorkflowProgress(NO_WORKFLOW_RUNS, 'w1', PHASES, agents),
        'w1',
        status
      );
      return foldWorkflows(
        [{ tool_id: 'w1', tool_kind: 'workflow', result: 'launched', is_error: false }],
        runs
      ).get('w1')!;
    }

    function render(workflow: WorkflowView | null): HTMLElement {
      setTool(
        makeTool({
          tool_name: 'Workflow',
          input: { kind: 'workflow', title: 'rec-wf2', args: [] },
          result: 'Workflow launched in background',
        })
      );
      fixture.componentRef.setInput('workflow', workflow);
      fixture.detectChanges();
      return fixture.nativeElement as HTMLElement;
    }

    function q(el: Element, id: string): string | undefined {
      return el.querySelector(`[data-testid="${id}"]`)?.textContent?.replace(/\s+/g, ' ').trim();
    }

    function qa(el: Element, id: string): string[] {
      return Array.from(el.querySelectorAll(`[data-testid="${id}"]`)).map(
        (e) => e.textContent?.replace(/\s+/g, ' ').trim() ?? ''
      );
    }

    it('shows the status and the phase counter in the header of a finished workflow', () => {
      const el = render(workflowView('completed'));
      expect(q(el, 'tool-meta')).toBe('phase 2/2 · done');
      expect(q(el, 'tool-name')).toBe('Workflow');
      expect(q(el, 'tool-status')).toBe('✓');
    });

    it('lists the phases in order with their agents, tools, counts and durations', () => {
      const el = render(workflowView('completed'));
      component.toggleCollapsed();
      fixture.detectChanges();

      expect(qa(el, 'workflow-phase-title')).toEqual(['1. Prepare', '2. Finish']);
      const phases = Array.from(el.querySelectorAll('[data-testid="workflow-phase"]'));
      expect(qa(phases[0], 'workflow-agent-label')).toEqual(['agent-a', 'agent-b']);
      expect(qa(phases[0], 'workflow-agent-meta')).toEqual([
        'done · 1 tool · 8.2s',
        'done · 1 tool · 8.1s',
      ]);
      expect(qa(phases[0], 'workflow-agent-tool')).toEqual([
        'Bash echo REC-WFA-ok',
        'Bash echo REC-WFB-ok',
      ]);
      expect(qa(phases[0], 'workflow-agent-result')).toEqual(['agent done', 'agent done']);
      expect(qa(phases[1], 'workflow-agent-label')).toEqual(['agent-c']);
      expect(qa(phases[1], 'workflow-agent-meta')).toEqual(['failed · 0 tools · 23ms']);
      expect(phases[1].querySelector('[data-testid="workflow-agent-tool"]')).toBeNull();
      expect(phases[1].querySelector('[data-testid="workflow-agent-result"]')).toBeNull();
      expect(
        phases[1].querySelector('[data-testid="workflow-agent"]')?.getAttribute('data-status')
      ).toBe('error');
    });

    it('is expanded while the workflow runs and collapsed after it ends', () => {
      const running = workflowView('running', [
        { ...AGENTS[0], state: 'running', result_preview: 'partial' },
      ]);
      const el = render(running);
      expect(el.querySelector('[data-testid="tool-body"]')).not.toBeNull();
      expect(q(el, 'tool-meta')).toBe('phase 1/2 · running');
      expect(qa(el, 'workflow-agent-result')).toEqual([]);

      fixture.componentRef.setInput('workflow', workflowView('completed'));
      fixture.detectChanges();
      expect(el.querySelector('[data-testid="tool-body"]')).toBeNull();
    });

    it('keeps the choice of the user over the status', () => {
      const el = render(workflowView('running', [{ ...AGENTS[0], state: 'running' }]));
      component.toggleCollapsed();
      fixture.detectChanges();
      expect(el.querySelector('[data-testid="tool-body"]')).toBeNull();

      fixture.componentRef.setInput('workflow', workflowView('completed'));
      fixture.detectChanges();
      expect(el.querySelector('[data-testid="tool-body"]')).toBeNull();
    });

    it('updates the block when a later snapshot arrives', () => {
      const el = render(workflowView('running', [{ ...AGENTS[0], state: 'running' }]));
      expect(qa(el, 'workflow-agent-meta')).toEqual(['running · 1 tool · 8.2s']);

      fixture.componentRef.setInput('workflow', workflowView('completed'));
      fixture.detectChanges();
      component.toggleCollapsed();
      fixture.detectChanges();
      expect(qa(el, 'workflow-agent-meta')).toHaveLength(3);
      expect(q(el, 'tool-meta')).toBe('phase 2/2 · done');
    });

    it('shows a failed workflow as an error and a stopped one as stopped', () => {
      const failed = render(workflowView('error'));
      expect(q(failed, 'tool-meta')).toBe('phase 2/2 · failed');
      expect(q(failed, 'tool-status')).toBe('✗');

      fixture.componentRef.setInput('workflow', workflowView('stopped'));
      fixture.detectChanges();
      expect(q(failed, 'tool-meta')).toBe('phase 2/2 · stopped');
      expect(q(failed, 'tool-status')).toBe('⊘');
    });

    it('renders text from the snapshot as text, never as markup', () => {
      const el = render(
        workflowView('completed', [
          {
            ...AGENTS[0],
            label: '<img src=x data-testid="pwn">',
            last_tool_summary: '<b>bold</b>',
            result_preview: '<script>alert(1)</script>',
          },
        ])
      );
      component.toggleCollapsed();
      fixture.detectChanges();
      expect(el.querySelector('[data-testid="pwn"]')).toBeNull();
      expect(el.querySelector('[data-testid="workflow-agent"] b')).toBeNull();
      expect(el.querySelector('[data-testid="workflow-agent"] script')).toBeNull();
      expect(q(el, 'workflow-agent-label')).toBe('<img src=x data-testid="pwn">');
      expect(q(el, 'workflow-agent-result')).toBe('<script>alert(1)</script>');
    });

    it('renders a workflow without a snapshot from the call alone', () => {
      const el = render(null);
      expect(q(el, 'tool-meta')).toBeUndefined();
      component.toggleCollapsed();
      fixture.detectChanges();
      expect(el.querySelector('[data-testid="workflow-phases"]')).toBeNull();
    });
  });
});
