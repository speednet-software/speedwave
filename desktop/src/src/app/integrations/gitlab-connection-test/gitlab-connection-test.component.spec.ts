import { describe, it, expect, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { GitlabConnectionTestComponent } from './gitlab-connection-test.component';
import { TauriService } from '../../services/tauri.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { createDeferred } from '../../testing/deferred';
import type { GitLabTestResult } from '../../models/integration';

function result(overrides?: Partial<GitLabTestResult>): GitLabTestResult {
  return {
    tested_host_url: 'https://gitlab.example.com',
    api: { ok: true, error: null },
    git: { ok: true, error: null },
    repos: [],
    ...overrides,
  };
}

describe('GitlabConnectionTestComponent', () => {
  let fixture: ComponentFixture<GitlabConnectionTestComponent>;
  let tauri: MockTauriService;
  let calls: { cmd: string; args?: Record<string, unknown> }[];
  let response: () => Promise<unknown>;

  const el = (id: string): HTMLElement | null =>
    fixture.nativeElement.querySelector(`[data-testid="${id}"]`);
  const text = (id: string): string => el(id)?.textContent?.replace(/\s+/g, ' ').trim() ?? '';
  const settle = async (): Promise<void> => {
    await fixture.whenStable();
    await new Promise((resolve) => setTimeout(resolve, 0));
    fixture.detectChanges();
  };
  const clickTest = async (): Promise<void> => {
    (el('gitlab-test-button') as HTMLButtonElement).click();
    await settle();
  };

  beforeEach(() => {
    calls = [];
    response = async () => result();
    tauri = new MockTauriService();
    tauri.invokeHandler = async (cmd, args) => {
      calls.push({ cmd, args });
      return response();
    };
    TestBed.configureTestingModule({
      imports: [GitlabConnectionTestComponent],
      providers: [{ provide: TauriService, useValue: tauri }],
    });
    fixture = TestBed.createComponent(GitlabConnectionTestComponent);
    fixture.componentRef.setInput('project', 'proj');
    fixture.componentRef.setInput('hostUrl', 'https://gitlab.example.com/projA');
    fixture.componentRef.setInput('token', 'glpat-typed');
    fixture.detectChanges();
  });

  it('shows no result before the first click', () => {
    expect(el('gitlab-test-result')).toBeNull();
    expect(calls).toEqual([]);
  });

  it('tests the values typed in the form', async () => {
    await clickTest();

    expect(calls).toEqual([
      {
        cmd: 'test_gitlab_connection',
        args: {
          project: 'proj',
          hostUrl: 'https://gitlab.example.com/projA',
          token: 'glpat-typed',
        },
      },
    ]);
  });

  it('sends no token when the token field is empty, so the saved token is used', async () => {
    fixture.componentRef.setInput('token', '');
    fixture.detectChanges();

    await clickTest();

    expect(calls[0].args).toEqual({
      project: 'proj',
      hostUrl: 'https://gitlab.example.com/projA',
      token: null,
    });
  });

  it('performs requests on every click and shows the latest result', async () => {
    await clickTest();
    expect(text('gitlab-test-api')).toContain('ok');

    response = async () => result({ api: { ok: false, error: 'GitLab API odpowiedział 401' } });
    await clickTest();

    expect(calls).toHaveLength(2);
    expect(text('gitlab-test-api')).toContain('GitLab API odpowiedział 401');
  });

  it('shows the tested address and the outcome of the API, git and each repository', async () => {
    response = async () =>
      result({
        tested_host_url: 'https://gitlab.example.com/projA',
        api: { ok: false, error: 'API 404' },
        git: { ok: true, error: null },
        repos: [
          { entry: 'grupa/repo', ok: true, error: null },
          { entry: 'grupa/*', ok: false, error: 'Nie udało się przetestować' },
        ],
      });

    await clickTest();

    expect(text('gitlab-test-host')).toContain('https://gitlab.example.com/projA');
    expect(text('gitlab-test-api')).toContain('API 404');
    expect(text('gitlab-test-git')).toContain('ok');
    expect(text('gitlab-test-repo-grupa/repo')).toContain('ok');
    expect(text('gitlab-test-repo-grupa/*')).toContain('Nie udało się przetestować');
  });

  it('shows the error of a failed command', async () => {
    response = async () => {
      throw new Error('project not found');
    };

    await clickTest();

    expect(text('gitlab-test-failure')).toBe('project not found');
    expect(el('gitlab-test-result')).toBeNull();
  });

  it('disables the button while a test is running', async () => {
    const pending = createDeferred<GitLabTestResult>();
    response = () => pending.promise;

    (el('gitlab-test-button') as HTMLButtonElement).click();
    fixture.detectChanges();
    expect((el('gitlab-test-button') as HTMLButtonElement).disabled).toBe(true);

    pending.resolve(result());
    await settle();
    expect((el('gitlab-test-button') as HTMLButtonElement).disabled).toBe(false);
  });
});
