import { describe, it, expect, beforeEach } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { Router, RouterModule, UrlTree } from '@angular/router';
import { browserFlagGuard } from './browser-flag.guard';
import { FeatureFlagsService } from '../services/feature-flags.service';
import { FakeFeatureFlagsService } from '../testing/fake-feature-flags.service';

describe('browserFlagGuard', () => {
  let flags: FakeFeatureFlagsService;
  let router: Router;

  beforeEach(async () => {
    flags = new FakeFeatureFlagsService();
    await TestBed.configureTestingModule({
      imports: [RouterModule.forRoot([])],
      providers: [{ provide: FeatureFlagsService, useValue: flags }],
    }).compileComponents();
    router = TestBed.inject(Router);
  });

  function run(): ReturnType<typeof browserFlagGuard> {
    return TestBed.runInInjectionContext(() => browserFlagGuard({} as never, {} as never));
  }

  it('allows the browser view while the flag is on', () => {
    flags.setFlag('browser', true);
    expect(run()).toBe(true);
  });

  it('redirects to /chat while the flag is off', () => {
    const result = run();
    expect(result).toBeInstanceOf(UrlTree);
    expect(router.serializeUrl(result as UrlTree)).toBe('/chat');
  });
});
