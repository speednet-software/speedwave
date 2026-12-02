import { ChangeDetectionStrategy, Component, computed, inject, input, signal } from '@angular/core';
import { TauriService } from '../../services/tauri.service';
import { testGitlabConnection } from '../../services/tauri-commands.generated';
import { GitLabTestResult } from '../../models/integration';
import { errorText } from '../../shared/error-text';

interface TestRow {
  id: string;
  label: string;
  ok: boolean;
  error: string | null;
}

/** Test button of the GitLab configuration and the result of the last click. */
@Component({
  selector: 'app-gitlab-connection-test',
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <div class="my-4" data-testid="gitlab-test">
      <button
        type="button"
        class="pill accent hover:bg-[var(--accent-soft)]"
        data-testid="gitlab-test-button"
        [disabled]="running()"
        (click)="test()"
      >
        {{ running() ? 'Testing…' : 'Test connection' }}
      </button>

      @if (failure()) {
        <p class="mt-2 text-[12px] text-red-300" role="alert" data-testid="gitlab-test-failure">
          {{ failure() }}
        </p>
      }

      @if (result(); as current) {
        <div class="mt-2 text-[12px]" data-testid="gitlab-test-result">
          <p class="mono mb-1 text-[var(--ink-mute)]" data-testid="gitlab-test-host">
            Tested {{ current.tested_host_url }}
          </p>
          @for (row of rows(); track row.id) {
            <div class="py-1" [attr.data-testid]="'gitlab-test-' + row.id">
              <span class="mono text-[var(--ink)]">{{ row.label }}</span>
              <span class="pill ml-2" [class.green]="row.ok" [class.amber]="!row.ok">{{
                row.ok ? 'ok' : 'failed'
              }}</span>
              @if (row.error) {
                <p class="mt-1 text-red-300">{{ row.error }}</p>
              }
            </div>
          }
        </div>
      }
    </div>
  `,
})
export class GitlabConnectionTestComponent {
  readonly project = input.required<string>();
  readonly hostUrl = input.required<string>();
  readonly token = input.required<string>();

  protected readonly running = signal(false);
  protected readonly result = signal<GitLabTestResult | null>(null);
  protected readonly failure = signal('');
  protected readonly rows = computed<TestRow[]>(() => {
    const current = this.result();
    if (!current) return [];
    return [
      { id: 'api', label: 'API', ...current.api },
      { id: 'git', label: 'git', ...current.git },
      ...current.repos.map((repo) => ({
        id: 'repo-' + repo.entry,
        label: repo.entry,
        ok: repo.ok,
        error: repo.error,
      })),
    ];
  });

  private readonly tauri = inject(TauriService);

  protected async test(): Promise<void> {
    if (this.running()) return;
    this.running.set(true);
    this.failure.set('');
    try {
      this.result.set(
        await testGitlabConnection<GitLabTestResult>(this.tauri, {
          project: this.project(),
          hostUrl: this.hostUrl(),
          token: this.token() === '' ? null : this.token(),
        })
      );
    } catch (e: unknown) {
      this.result.set(null);
      this.failure.set(errorText(e));
    } finally {
      this.running.set(false);
    }
  }
}
