import { describe, it, expect, beforeEach } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { ProjectAccessService } from './project-access.service';
import { TauriService } from './tauri.service';
import { LoggerService } from './logger.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { makeMockLogger } from '../testing/mock-logger';

describe('ProjectAccessService', () => {
  let mockTauri: MockTauriService;
  let service: ProjectAccessService;

  beforeEach(() => {
    mockTauri = new MockTauriService();
    TestBed.configureTestingModule({
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: makeMockLogger() },
      ],
    });
    service = TestBed.inject(ProjectAccessService);
  });

  it('is not read-only until the settings of the project were read', () => {
    expect(service.isReadOnly('acme')).toBe(false);
  });

  it('records the read-only mode of each project on its own', async () => {
    mockTauri.invokeHandler = async (_cmd: string, args?: Record<string, unknown>) => ({
      read_only: args?.['project'] === 'acme',
    });

    await service.refresh('acme');
    await service.refresh('resql');

    expect(service.isReadOnly('acme')).toBe(true);
    expect(service.isReadOnly('resql')).toBe(false);
  });

  it('keeps the known value when a read fails', async () => {
    service.record('acme', true);
    mockTauri.invokeHandler = async () => {
      throw new Error('boom');
    };

    await service.refresh('acme');

    expect(service.isReadOnly('acme')).toBe(true);
  });

  it('takes the mode a save returned', () => {
    service.record('acme', true);
    service.record('acme', false);
    expect(service.isReadOnly('acme')).toBe(false);
  });
});
