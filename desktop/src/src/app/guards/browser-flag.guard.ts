import { CanActivateFn, Router } from '@angular/router';
import { inject } from '@angular/core';
import { FeatureFlagsService } from '../services/feature-flags.service';

/** Opens /browser only while the browser flag is on; otherwise redirects to /chat. */
export const browserFlagGuard: CanActivateFn = () =>
  inject(FeatureFlagsService).enabled('browser') || inject(Router).createUrlTree(['/chat']);
