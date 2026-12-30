import { describe, it, expect, vi, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router } from '@angular/router';
import { ErrorBlockComponent } from './error-block.component';
import { ChatStateService } from '../../services/chat-state.service';
import type { ErrorBlockKind } from '../../models/chat';
import { HarnessService } from '../../services/harness.service';

describe('ErrorBlockComponent', () => {
  let component: ErrorBlockComponent;
  let fixture: ComponentFixture<ErrorBlockComponent>;
  let navigate: ReturnType<typeof vi.fn>;

  beforeEach(async () => {
    navigate = vi.fn();
    await TestBed.configureTestingModule({
      imports: [ErrorBlockComponent],
      providers: [
        { provide: Router, useValue: { navigateByUrl: navigate } },
        { provide: ChatStateService, useValue: { activeTabProject: () => 'acme' } },
        { provide: HarnessService, useValue: { name: () => 'Codex' } },
      ],
    }).compileComponents();

    fixture = TestBed.createComponent(ErrorBlockComponent);
    component = fixture.componentInstance;
  });

  function setInputs(content: string, kind: ErrorBlockKind = 'generic'): void {
    fixture.componentRef.setInput('content', content);
    fixture.componentRef.setInput('kind', kind);
    fixture.detectChanges();
  }

  function el(): HTMLElement {
    return fixture.nativeElement as HTMLElement;
  }

  it('happy: renders content and default generic shape', () => {
    setInputs('Something went wrong');
    expect(el().textContent).toContain('Something went wrong');
    const wrapper = el().querySelector('[data-testid="error-block"]');
    expect(wrapper?.getAttribute('data-kind')).toBe('generic');
    expect(wrapper?.classList.contains('border-l-2')).toBe(true);
    expect(wrapper?.className).toContain('border-red-500/50');
  });

  const redKinds: ErrorBlockKind[] = [
    'rate_limit',
    'network',
    'session_exited',
    'broken_pipe',
    'api_server_interrupted',
    'connection_interrupted',
    'response_stalled',
    'host_slept',
    'generic',
  ];
  for (const kind of redKinds) {
    it(`happy: ${kind} renders a red timeline border (no amber, no gray)`, () => {
      setInputs('oops', kind);
      const wrapper = el().querySelector('[data-testid="error-block"]');
      expect(wrapper?.classList.contains('border-l-2')).toBe(true);
      expect(wrapper?.className).toContain('border-red-500/50');
      expect(wrapper?.className).not.toContain('border-[var(--amber)]/50');
      expect(wrapper?.className).not.toContain('border-[var(--ink-mute)]/50');
      const hasAction = kind === 'session_exited' || kind === 'broken_pipe';
      if (hasAction) {
        expect(el().querySelector('[data-testid="error-action"]')).toBeTruthy();
      } else {
        expect(el().querySelector('[data-testid="error-action"]')).toBeNull();
      }
    });
  }

  const amberKinds: ErrorBlockKind[] = ['no_active_project', 'session_starting', 'auth_required'];
  for (const kind of amberKinds) {
    it(`happy: ${kind} renders an amber timeline with an action button`, () => {
      setInputs('please do X', kind);
      const wrapper = el().querySelector('[data-testid="error-block"]');
      expect(wrapper?.classList.contains('border-l-2')).toBe(true);
      expect(wrapper?.className).toContain('border-[var(--amber)]/50');
      expect(wrapper?.className).not.toContain('border-red-500/50');
      expect(el().querySelector('[data-testid="error-action"]')).toBeTruthy();
    });
  }

  it('happy: stopped_by_user renders a muted gray timeline', () => {
    setInputs('turn cancelled', 'stopped_by_user');
    const wrapper = el().querySelector('[data-testid="error-block"]');
    expect(wrapper?.className).toContain('border-[var(--ink-mute)]/50');
    expect(wrapper?.className).not.toContain('border-red-500/50');
  });

  it('label: each kind produces an expected label', () => {
    const map: Record<ErrorBlockKind, string> = {
      rate_limit: '⚠ rate_limit',
      network: '⚠ network_error',
      session_exited: '⚠ session_exited',
      broken_pipe: '⚠ broken_pipe',
      no_active_project: 'no active project',
      session_starting: 'session starting',
      auth_required: 'auth required',
      stopped_by_user: '■ stopped by user',
      api_server_interrupted: '⚠ api_interrupted',
      connection_interrupted: '⚠ connection_interrupted',
      response_stalled: '⚠ response_stalled',
      host_slept: '⚠ host_slept',
      generic: '⚠ error',
    };
    for (const [kind, expected] of Object.entries(map) as Array<[ErrorBlockKind, string]>) {
      setInputs('x', kind);
      const label = el().querySelector('[data-testid="error-label"]');
      expect(label?.textContent?.trim()).toBe(expected);
    }
  });

  it('edge: empty content still renders without crash', () => {
    setInputs('');
    expect(el().querySelector('[data-testid="error-block"]')).toBeTruthy();
  });

  it('edge: very long content renders in full', () => {
    const long = 'x'.repeat(5000);
    setInputs(long);
    expect(el().textContent).toContain(long);
  });

  it('state: actionable variant emits actioned on click', () => {
    setInputs('auth', 'auth_required');
    const spy = vi.fn();
    component.actioned.subscribe(spy);
    const actionBtn = el().querySelector(
      '[data-testid="error-action"]'
    ) as HTMLButtonElement | null;
    actionBtn?.click();
    expect(spy).toHaveBeenCalledTimes(1);
  });

  it('state: the auth_required action opens the LLM provider of the tab project', () => {
    setInputs('auth', 'auth_required');
    (el().querySelector('[data-testid="error-action"]') as HTMLButtonElement).click();
    expect(navigate).toHaveBeenCalledWith('/projects/acme/llm');
  });

  it('state: other actionable variants do not navigate', () => {
    setInputs('no project', 'no_active_project');
    (el().querySelector('[data-testid="error-action"]') as HTMLButtonElement).click();
    expect(navigate).not.toHaveBeenCalled();
  });

  it('state: passive variants do not emit on any interaction', () => {
    setInputs('boom', 'network');
    const spy = vi.fn();
    component.actioned.subscribe(spy);
    fixture.detectChanges();
    expect(spy).not.toHaveBeenCalled();
  });

  it('ARIA: wrapper has role=alert; aria-live is polite only for stopped_by_user', () => {
    setInputs('turn cancelled', 'stopped_by_user');
    const wrapper = el().querySelector('[data-testid="error-block"]');
    expect(wrapper?.getAttribute('role')).toBe('alert');
    expect(wrapper?.getAttribute('aria-live')).toBe('polite');
  });

  it('ARIA: aria-live is assertive for failure variants (red and amber)', () => {
    setInputs('pick', 'no_active_project');
    let wrapper = el().querySelector('[data-testid="error-block"]');
    expect(wrapper?.getAttribute('role')).toBe('alert');
    expect(wrapper?.getAttribute('aria-live')).toBe('assertive');

    setInputs('boom', 'rate_limit');
    wrapper = el().querySelector('[data-testid="error-block"]');
    expect(wrapper?.getAttribute('aria-live')).toBe('assertive');
  });

  it('ARIA: action button is a real <button> with accessible text', () => {
    setInputs('pick', 'no_active_project');
    const action = el().querySelector('[data-testid="error-action"]') as HTMLButtonElement | null;
    expect(action?.tagName).toBe('BUTTON');
    expect(action?.textContent?.trim().length ?? 0).toBeGreaterThan(0);
  });

  it('data-kind attribute reflects the current kind', () => {
    setInputs('x', 'rate_limit');
    expect(el().querySelector('[data-testid="error-block"]')?.getAttribute('data-kind')).toBe(
      'rate_limit'
    );
    setInputs('x', 'auth_required');
    expect(el().querySelector('[data-testid="error-block"]')?.getAttribute('data-kind')).toBe(
      'auth_required'
    );
  });

  describe('watchdog explanation line', () => {
    const explained: Array<[ErrorBlockKind, string]> = [
      [
        'api_server_interrupted',
        'The API server interrupted the response mid-stream (an API-side error, not a Speedwave failure). The content above may be incomplete. Retry the message.',
      ],
      [
        'connection_interrupted',
        'The connection to the API dropped mid-response (network, VPN, or the server closed the connection). The content above may be incomplete. Retry the message.',
      ],
      [
        'response_stalled',
        'The API stopped sending the response and Codex stopped waiting for it. The content above may be incomplete. Retry the message.',
      ],
      [
        'host_slept',
        'The computer went to sleep mid-response and the stream was interrupted. The content above may be incomplete. Retry the message.',
      ],
    ];

    for (const [kind, text] of explained) {
      it(`happy: ${kind} renders its explanation as a second line under the content`, () => {
        setInputs('API Error: something mid-response.', kind);
        const explanation = el().querySelector('[data-testid="error-explanation"]');
        expect(explanation?.textContent?.trim()).toBe(text);
      });
    }

    it('edge: generic renders no explanation element', () => {
      setInputs('Something went wrong', 'generic');
      expect(el().querySelector('[data-testid="error-explanation"]')).toBeNull();
    });

    it('edge: an existing kind with no configured explanation renders no explanation element', () => {
      setInputs('boom', 'rate_limit');
      expect(el().querySelector('[data-testid="error-explanation"]')).toBeNull();
    });

    it('component: explanation() signal mirrors the rendered element, and is undefined for generic', () => {
      setInputs('boom', 'host_slept');
      expect(component.explanation()).toBe(explained.find(([k]) => k === 'host_slept')?.[1]);
      setInputs('boom', 'generic');
      expect(component.explanation()).toBeUndefined();
    });
  });
});
