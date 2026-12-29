import { CanActivateFn, Router, UrlTree } from '@angular/router';
import { inject } from '@angular/core';
import { ProjectStateService } from '../services/project-state.service';
import { isProjectSection } from '../projects/project-sections';

/**
 * Keeps a project subsection route on a registered project and a valid subsection.
 * @param route - The activated route.
 */
export const projectSectionGuard: CanActivateFn = async (route) => {
  const router = inject(Router);
  const projectState = inject(ProjectStateService);
  await projectState.whenLoaded();
  const project = route.paramMap.get('project') ?? '';
  const section = route.paramMap.get('section') ?? '';
  let result: boolean | UrlTree = true;
  if (!isRegistered(projectState, project)) {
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
export const projectPluginGuard: CanActivateFn = async (route) => {
  const router = inject(Router);
  const projectState = inject(ProjectStateService);
  await projectState.whenLoaded();
  const project = route.paramMap.get('project') ?? '';
  return isRegistered(projectState, project) || router.createUrlTree(['/projects']);
};

/**
 * Sends a route of the removed Integrations or Plugins view to the default project's equivalent.
 * @param route - The activated route.
 */
export const defaultProjectRedirectGuard: CanActivateFn = async (route) => {
  const router = inject(Router);
  const projectState = inject(ProjectStateService);
  await projectState.whenLoaded();
  const project = projectState.defaultProject();
  const section = String(route.data['section']);
  const slug = route.paramMap.get('slug');
  const segments = slug === null ? [section] : [section, slug];
  return project === null
    ? router.createUrlTree(['/projects'])
    : router.createUrlTree(['/projects', project, ...segments]);
};

function isRegistered(projectState: ProjectStateService, project: string): boolean {
  return projectState.projects().some((entry) => entry.name === project);
}
