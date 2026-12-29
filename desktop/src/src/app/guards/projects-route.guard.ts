import { CanActivateFn, Router, UrlTree } from '@angular/router';
import { inject } from '@angular/core';
import { ProjectStateService } from '../services/project-state.service';
import { isProjectSection } from '../projects/project-sections';

/**
 * Keeps a project subsection route on a registered project and a valid subsection.
 * @param route - The activated route.
 */
export const projectSectionGuard: CanActivateFn = (route) => {
  const router = inject(Router);
  const project = route.paramMap.get('project') ?? '';
  const section = route.paramMap.get('section') ?? '';
  let result: boolean | UrlTree = true;
  if (!isRegistered(project)) {
    result = router.createUrlTree(['/projects']);
  } else if (!isProjectSection(section)) {
    result = router.createUrlTree(['/projects', project, 'general']);
  }
  return result;
};

/**
 * Keeps a plugin detail route on a registered project.
 * @param route - The activated route.
 */
export const projectPluginGuard: CanActivateFn = (route) => {
  const project = route.paramMap.get('project') ?? '';
  return isRegistered(project) || inject(Router).createUrlTree(['/projects']);
};

/**
 * Sends a route of the removed Integrations or Plugins view to the default project's equivalent.
 * @param route - The activated route.
 */
export const defaultProjectRedirectGuard: CanActivateFn = (route) => {
  const router = inject(Router);
  const project = inject(ProjectStateService).defaultProject();
  const section = String(route.data['section']);
  const slug = route.paramMap.get('slug');
  const segments = slug === null ? [section] : [section, slug];
  return project === null
    ? router.createUrlTree(['/projects'])
    : router.createUrlTree(['/projects', project, ...segments]);
};

function isRegistered(project: string): boolean {
  return inject(ProjectStateService)
    .projects()
    .some((entry) => entry.name === project);
}
