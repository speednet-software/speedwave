import { CanActivateFn } from '@angular/router';
import { inject } from '@angular/core';
import { Router } from '@angular/router';
import { projectSectionPath } from '../projects/project-sections';
import { ProjectStateService } from '../services/project-state.service';

/** Redirects to the LLM provider of the default project if Claude authentication is incomplete. */
export const authRequiredGuard: CanActivateFn = () => {
  const router = inject(Router);
  const projectState = inject(ProjectStateService);
  const project = projectState.defaultProject();
  return projectState.statusOf(project) === 'auth_required'
    ? router.parseUrl(projectSectionPath(project, 'llm'))
    : true;
};
