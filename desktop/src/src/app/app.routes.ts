import { Routes } from '@angular/router';
import { setupCompleteGuard } from './guards/setup-complete.guard';
import { setupNotCompleteGuard } from './guards/setup-not-complete.guard';
import { settingsUnsavedChangesGuard } from './guards/settings-unsaved-changes.guard';
import { browserFlagGuard } from './guards/browser-flag.guard';
import {
  defaultProjectRedirectGuard,
  projectPluginGuard,
  projectSectionGuard,
} from './guards/projects-route.guard';

export const routes: Routes = [
  {
    path: 'setup',
    canActivate: [setupNotCompleteGuard],
    loadComponent: () =>
      import('./setup/setup-wizard.component').then((m) => m.SetupWizardComponent),
  },
  {
    path: '',
    canActivate: [setupCompleteGuard],
    loadComponent: () => import('./shell/shell.component').then((m) => m.ShellComponent),
    children: [
      { path: '', redirectTo: 'chat', pathMatch: 'full' },
      {
        path: 'chat',
        loadComponent: () => import('./chat/chat.component').then((m) => m.ChatComponent),
      },
      {
        path: 'projects',
        canDeactivate: [settingsUnsavedChangesGuard],
        loadComponent: () =>
          import('./projects/projects.component').then((m) => m.ProjectsComponent),
      },
      {
        path: 'projects/:project/plugins/:slug',
        canActivate: [projectPluginGuard],
        canDeactivate: [settingsUnsavedChangesGuard],
        loadComponent: () =>
          import('./projects/projects.component').then((m) => m.ProjectsComponent),
      },
      {
        path: 'projects/:project/:section',
        canActivate: [projectSectionGuard],
        canDeactivate: [settingsUnsavedChangesGuard],
        loadComponent: () =>
          import('./projects/projects.component').then((m) => m.ProjectsComponent),
      },
      {
        path: 'integrations',
        canActivate: [defaultProjectRedirectGuard],
        data: { section: 'integrations' },
        children: [],
      },
      {
        path: 'plugins',
        canActivate: [defaultProjectRedirectGuard],
        data: { section: 'plugins' },
        children: [],
      },
      {
        path: 'plugins/:slug',
        canActivate: [defaultProjectRedirectGuard],
        data: { section: 'plugins' },
        children: [],
      },
      {
        path: 'meeting-transcription',
        loadComponent: () =>
          import('./meeting-transcription/meeting-transcription.component').then(
            (m) => m.MeetingTranscriptionComponent
          ),
      },
      {
        path: 'usage',
        loadComponent: () =>
          import('./usage-view/usage-view.component').then((m) => m.UsageViewComponent),
      },
      {
        path: 'browser',
        canActivate: [browserFlagGuard],
        loadComponent: () =>
          import('./browser-view/browser-view.component').then((m) => m.BrowserViewComponent),
      },
      {
        path: 'settings',
        canDeactivate: [settingsUnsavedChangesGuard],
        loadComponent: () =>
          import('./settings/settings.component').then((m) => m.SettingsComponent),
      },
      {
        path: 'logs',
        loadComponent: () => import('./system/system.component').then((m) => m.SystemComponent),
      },
    ],
  },
];
