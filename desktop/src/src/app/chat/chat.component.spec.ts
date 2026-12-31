import { describe, it, expect, vi, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router } from '@angular/router';
import { RouterModule } from '@angular/router';
import { By } from '@angular/platform-browser';
import { ChatComponent } from './chat.component';
import { ComposerComponent } from './composer/composer.component';
import { ChatMessageListComponent } from './message-list/chat-message-list.component';
import { ModalOverlayComponent } from '../shell/modal-overlay/modal-overlay.component';
import { TauriService } from '../services/tauri.service';
import { ChatStateService } from '../services/chat-state.service';
import { ChatSessionStore } from '../services/chat-session-store';
import { PlanUsageService } from '../services/plan-usage.service';
import { ProjectStateService } from '../services/project-state.service';
import { UiStateService } from '../services/ui-state.service';
import { LoggerService } from '../services/logger.service';
import { TranscriptionService } from '../services/transcription.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { CHAT_TITLE_CHANGED_EVENT } from '../models/chat';
import { createDeferred } from '../testing/deferred';
import { makeMockLogger } from '../testing/mock-logger';
import { makeStagedImage } from '../testing/attachments';
import { makeRunningPair } from '../testing/chat-pair';
import type { LeftPair, SignIn } from '../models/llm-configuration';

function composerOf(f: ComponentFixture<ChatComponent>): ComposerComponent {
  return f.debugElement.query(By.directive(ComposerComponent))
    .componentInstance as ComposerComponent;
}

describe('ChatComponent', () => {
  let component: ChatComponent;
  let fixture: ComponentFixture<ChatComponent>;
  let mockTauri: MockTauriService;
  let chatState: ChatStateService;
  let projectState: ProjectStateService;
  let uiState: UiStateService;
  let mockLogger: ReturnType<typeof makeMockLogger>;

  beforeEach(async () => {
    mockTauri = new MockTauriService();
    mockLogger = makeMockLogger();

    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'list_projects':
          return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
        case 'get_bundle_reconcile_state':
          return {
            phase: 'done',
            in_progress: false,
            last_error: null,
            pending_running_projects: [],
            applied_bundle_id: null,
          };
        case 'check_containers_running':
          return true;
        case 'start_containers':
          return undefined;
        case 'start_chat':
          return undefined;
        case 'send_message':
          return undefined;
        case 'list_effort_levels':
          return { provider_id: 'anthropic', kind: 'anthropic_oauth', model: '', base_url: null };
        default:
          return undefined;
      }
    };

    await TestBed.configureTestingModule({
      imports: [ChatComponent, RouterModule.forRoot([])],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: mockLogger },
      ],
    }).compileComponents();

    fixture = TestBed.createComponent(ChatComponent);
    component = fixture.componentInstance;
    chatState = TestBed.inject(ChatStateService);
    projectState = TestBed.inject(ProjectStateService);
    uiState = TestBed.inject(UiStateService);

    chatState._setState({ messages: [], currentBlocks: [], sessionStats: null });
    chatState.isStreaming = false;
  });

  it('does not mount its own pending changes bar', async () => {
    fixture.detectChanges();
    await fixture.whenStable();
    expect(fixture.nativeElement.querySelector('app-pending-changes-bar')).toBeNull();
  });

  describe('resumeConversation loading flag', () => {
    it('sets loadingTranscript true during fetch and false after it resolves', async () => {
      setProject('test');

      const pendingGetConversation = createDeferred();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_conversation') {
          await pendingGetConversation.promise;
          return { session_id: 's1', messages: [] };
        }
        return undefined;
      };

      const resumePromise = component.resumeConversation('11111111-1111-1111-1111-111111111111');
      const anyLoading = (): boolean =>
        [...chatState.tabs().values()].some((store) => store.loadingTranscriptFromState());
      await vi.waitFor(() => expect(anyLoading()).toBe(true));

      pendingGetConversation.resolve();
      await resumePromise;
      expect(anyLoading()).toBe(false);
      expect(chatState.loadingTranscriptFromState()).toBe(false);
    });

    it('clears loadingTranscript even when get_conversation fails', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_conversation') throw new Error('boom');
        return undefined;
      };

      await component.resumeConversation('11111111-1111-1111-1111-111111111111');

      expect(chatState.loadingTranscriptFromState()).toBe(false);
    });

    it('marks startingSession during resume so a racing send does not start a competing chat', async () => {
      setProject('test');
      const dispose = vi.fn();
      const begin = vi
        .spyOn(ChatSessionStore.prototype, 'beginStartingSession')
        .mockReturnValue(dispose);

      const pendingGetConversation = createDeferred();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_conversation') {
          await pendingGetConversation.promise;
          return { session_id: 's1', messages: [] };
        }
        return undefined;
      };

      try {
        const resumePromise = component.resumeConversation('11111111-1111-1111-1111-111111111111');
        await vi.waitFor(() => expect(begin).toHaveBeenCalledTimes(1));
        expect(dispose).not.toHaveBeenCalled();

        pendingGetConversation.resolve();
        await resumePromise;
        expect(dispose).toHaveBeenCalledTimes(1);
      } finally {
        begin.mockRestore();
      }
    });
  });

  describe('shell composition', () => {
    it('renders app-chat-header and app-chat-message-list once project is ready', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      expect(fixture.nativeElement.querySelector('app-chat-header')).toBeTruthy();
      expect(fixture.nativeElement.querySelector('app-chat-message-list')).toBeTruthy();
    });

    it('renders the choose-a-provider surface when status is no_provider', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'no_provider');
      await component.ngOnInit();
      fixture.detectChanges();

      const view = fixture.nativeElement.querySelector('[data-testid="chat-view-no-provider"]');
      expect(view).toBeTruthy();
      expect(view.textContent).toContain('No LLM provider selected');
      const link = view.querySelector('a');
      expect(link).toBeTruthy();
      expect(link.getAttribute('href')).toBe('/projects/test/llm');
      expect(fixture.nativeElement.querySelector('app-chat-header')).toBeTruthy();
      expect(fixture.nativeElement.querySelector('app-composer')).toBeNull();
    });
  });

  describe('start of the project of the active tab', () => {
    beforeEach(async () => {
      setProject('test');
      await chatState.openTab('acme');
    });

    it.each([
      ['checking', 'Checking containers...'],
      ['starting', 'Starting containers...'],
      ['rebuilding', 'Rebuilding container images...'],
    ] as const)('shows the progress of a %s project with a disabled composer', (status, text) => {
      projectState['setStatus']('acme', status);
      fixture.detectChanges();

      const view = fixture.nativeElement.querySelector('[data-testid="chat-view-starting"]');
      expect(view.textContent).toContain(text);
      expect(view.textContent).toContain('This is the first tab of acme');
      expect(
        fixture.nativeElement.querySelector('[data-testid="chat-start-composer"]').disabled
      ).toBe(true);
      expect(fixture.nativeElement.querySelector('app-composer')).toBeNull();
    });

    it('shows the error in the tab with the four actions and keeps the tab strip', () => {
      projectState.failStart('acme', 'Start failed');
      fixture.detectChanges();

      const view = fixture.nativeElement.querySelector('[data-testid="chat-view-starting"]');
      expect(view.textContent).toContain('Start failed');
      for (const id of ['retry', 'integrations', 'logs', 'close-tab']) {
        expect(view.querySelector(`[data-testid="chat-start-${id}"]`)).not.toBeNull();
      }
      expect(fixture.nativeElement.querySelector('app-chat-tabs')).not.toBeNull();
    });

    it.each([
      ['checking', 'checking containers failed'],
      ['starting', 'starting containers failed'],
      ['rebuilding', 'rebuilding images failed'],
      ['loading', 'project start failed'],
    ] as const)('names the step that was running when the start failed in %s', (status, step) => {
      projectState['setStatus']('acme', status);
      projectState.failStart('acme', 'Start failed\nsecond line');
      fixture.detectChanges();

      const view = fixture.nativeElement.querySelector('[data-testid="chat-view-starting"]');
      expect(view.querySelector('[data-testid="chat-start-error-step"]').textContent.trim()).toBe(
        `⚠ ${step}`
      );
      expect(view.querySelector('[data-testid="chat-start-error"]').textContent.trim()).toBe(
        'Start failed\nsecond line'
      );
    });

    it('says that the project is stopped and starts it from the tab', () => {
      projectState.markStopped('acme');
      fixture.detectChanges();
      const ensureStarted = vi.spyOn(projectState, 'ensureStarted').mockResolvedValue();

      const view = fixture.nativeElement.querySelector('[data-testid="chat-view-starting"]');
      expect(view.querySelector('[data-testid="chat-start-stopped"]').textContent.trim()).toBe(
        'The containers of acme are stopped.'
      );
      expect(view.querySelector('[data-testid="chat-start-progress"]')).toBeNull();
      view.querySelector('[data-testid="chat-start-stopped-start"]').click();

      expect(ensureStarted).toHaveBeenCalledWith('acme');
    });

    it('closes the tab of a stopped project', () => {
      projectState.markStopped('acme');
      fixture.detectChanges();
      const close = vi.spyOn(chatState, 'requestCloseTab').mockResolvedValue();

      fixture.nativeElement.querySelector('[data-testid="chat-start-stopped-close-tab"]').click();

      expect(close).toHaveBeenCalledWith(chatState.activeTabId());
    });

    it('retries the start of the tab project', () => {
      projectState.failStart('acme', 'Start failed');
      fixture.detectChanges();
      const retry = vi.spyOn(projectState, 'retry').mockResolvedValue();

      fixture.nativeElement.querySelector('[data-testid="chat-start-retry"]').click();

      expect(retry).toHaveBeenCalledWith('acme');
    });

    it('closes the tab from the error view', () => {
      projectState.failStart('acme', 'Start failed');
      fixture.detectChanges();
      const close = vi.spyOn(chatState, 'requestCloseTab').mockResolvedValue();

      fixture.nativeElement.querySelector('[data-testid="chat-start-close-tab"]').click();

      expect(close).toHaveBeenCalledWith(chatState.activeTabId());
    });

    it('links the integrations of the tab project from the start failure', () => {
      projectState.failStart('acme', 'Start failed');
      fixture.detectChanges();

      const link = fixture.nativeElement.querySelector('[data-testid="chat-start-integrations"]');

      expect(link.getAttribute('href')).toBe('/projects/acme/integrations');
    });
  });

  describe('handleStreamChunk Text', () => {
    it('accumulates text in currentBlocks and sets isStreaming to true', () => {
      chatState.handleStreamChunk({ chunk_type: 'Text', data: { content: 'Hello ' } });

      expect(chatState.currentBlocks).toHaveLength(1);
      expect(chatState.currentBlocks[0]).toEqual({ type: 'text', content: 'Hello ' });
      expect(chatState.isStreaming).toBe(true);

      chatState.handleStreamChunk({ chunk_type: 'Text', data: { content: 'world!' } });

      expect(chatState.currentBlocks).toHaveLength(1);
      expect(chatState.currentBlocks[0]).toEqual({ type: 'text', content: 'Hello world!' });
    });
  });

  describe('handleStreamChunk Result', () => {
    it('saves accumulated currentBlocks as assistant message and stops streaming', () => {
      chatState.handleStreamChunk({
        chunk_type: 'Text',
        data: { content: 'Accumulated response' },
      });

      expect(chatState.isStreaming).toBe(true);

      chatState.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc', total_cost: 0.05 },
      });

      expect(chatState.isStreaming).toBe(false);
      expect(chatState.currentBlocks).toHaveLength(0);
      expect(chatState.messages).toHaveLength(1);
      expect(chatState.messages[0].blocks[0]).toEqual({
        type: 'text',
        content: 'Accumulated response',
      });
    });

    it('does not add a message when currentBlocks is empty', () => {
      chatState.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'abc' },
      });

      expect(chatState.isStreaming).toBe(false);
      expect(chatState.messages).toHaveLength(0);
    });
  });

  describe('handleStreamChunk Error', () => {
    it('adds error block, finalizes message, and stops streaming', () => {
      chatState.isStreaming = true;
      chatState._setState({ currentBlocks: [{ type: 'text', content: 'partial data' }] });

      chatState.handleStreamChunk({
        chunk_type: 'Error',
        data: { content: 'Something went wrong' },
      });

      expect(chatState.isStreaming).toBe(false);
      expect(chatState.currentBlocks).toHaveLength(0);
      expect(chatState.messages).toHaveLength(1);
      expect(chatState.messages[0].blocks).toHaveLength(2);
      expect(chatState.messages[0].blocks[1]).toEqual({
        type: 'error',
        content: 'Something went wrong',
      });
    });
  });

  describe('handleStreamChunk ToolStart', () => {
    it('adds tool_use block to currentBlocks', () => {
      chatState.handleStreamChunk({
        chunk_type: 'ToolStart',
        data: { tool_id: 't1', tool_name: 'Read', kind: 'read' },
      });

      expect(chatState.currentBlocks).toHaveLength(1);
      const block = chatState.currentBlocks[0];
      expect(block.type).toBe('tool_use');
      if (block.type === 'tool_use') {
        expect(block.tool.tool_name).toBe('Read');
        expect(block.tool.status).toBe('running');
      }
    });
  });

  describe('handleStreamChunk Thinking', () => {
    it('creates thinking block', () => {
      chatState.handleStreamChunk({ chunk_type: 'Thinking', data: { content: 'hmm...' } });

      expect(chatState.currentBlocks).toHaveLength(1);
      expect(chatState.currentBlocks[0]).toEqual({
        type: 'thinking',
        content: 'hmm...',
        collapsed: true,
      });
    });
  });

  describe('sendMessage guards', () => {
    it('does not send when input text is empty', async () => {
      await component.sendMessage({ payload: '', displayText: '' });

      expect(chatState.messages).toHaveLength(0);
    });

    it('does not send when isStreaming is true', async () => {
      chatState.isStreaming = true;

      await component.sendMessage({ payload: 'Hello', displayText: 'Hello' });

      expect(chatState.messages).toHaveLength(0);
    });
  });

  describe('sendMessage success', () => {
    it('adds user message and sets isStreaming', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockResolvedValue(undefined);

      await component.sendMessage({ payload: 'Hello Claude', displayText: 'Hello Claude' });

      expect(chatState.messages).toHaveLength(1);
      expect(chatState.messages[0].role).toBe('user');
      expect(chatState.messages[0].blocks[0]).toEqual({ type: 'text', content: 'Hello Claude' });
      expect(chatState.isStreaming).toBe(true);
      expect(invokeSpy).toHaveBeenCalledWith('send_message', {
        blocks: [{ type: 'text', text: 'Hello Claude' }],
        displayText: 'Hello Claude',
        tabId: chatState.tabId,
      });
    });

    it('handles invoke failure by adding error message and stopping streaming', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'send_message') {
          throw new Error('Connection refused');
        }
        return undefined;
      };

      await component.sendMessage({ payload: 'Hello', displayText: 'Hello' });

      expect(chatState.isStreaming).toBe(false);
      expect(chatState.messages).toHaveLength(2);
      const errorBlock = chatState.messages[1].blocks[0];
      expect(errorBlock.type).toBe('error');
    });
  });

  describe('staged meeting transcript', () => {
    beforeEach(() => {
      setProject('test');
    });

    async function stage(target: 'new-chat' | 'current-chat' = 'current-chat'): Promise<void> {
      const transcription = TestBed.inject(TranscriptionService);
      const prior = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_transcript') {
          return {
            language: 'en',
            created_at: '2026-10-12T07:28:04Z',
            models_used: { live: null, finalize: null },
          };
        }
        if (cmd === 'get_transcript_markdown') return '# Meeting transcript';
        return prior(cmd);
      };
      await transcription.stageForChat('sess-1', target);
      mockTauri.invokeHandler = prior;
    }

    it('appends the transcript after a blank line and unstages it', async () => {
      await stage();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockResolvedValue(undefined);

      await component.sendMessage({ payload: 'summarize this', displayText: 'summarize this' });

      expect(invokeSpy).toHaveBeenCalledWith('send_message', {
        blocks: [{ type: 'text', text: 'summarize this\n\n# Meeting transcript' }],
        displayText: 'summarize this',
        tabId: chatState.tabId,
      });
      expect(chatState.activeStore().stagedTranscript()).toBeNull();
    });

    it('shows only the typed text in the local bubble', async () => {
      await stage();
      await component.sendMessage({ payload: 'summarize this', displayText: 'summarize this' });
      expect(chatState.messages[0].blocks[0]).toEqual({
        type: 'text',
        content: 'summarize this',
      });
    });

    it('sends the message alone once the transcript is unpinned', async () => {
      await stage();
      chatState.activeStore().unstageTranscript();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      invokeSpy.mockResolvedValue(undefined);

      await component.sendMessage({ payload: 'never mind', displayText: 'never mind' });

      expect(invokeSpy).toHaveBeenCalledWith('send_message', {
        blocks: [{ type: 'text', text: 'never mind' }],
        displayText: 'never mind',
        tabId: chatState.tabId,
      });
    });

    it('rides along with a message queued mid-stream', async () => {
      await stage();
      await component.onQueueRequested('summarize this');
      expect(chatState.pendingQueueFromState()?.text).toBe(
        'summarize this\n\n# Meeting transcript'
      );
      expect(chatState.activeStore().stagedTranscript()).toBeNull();
    });

    it('keeps the transcript staged when the send is refused mid-stream', async () => {
      await stage();
      chatState.isStreaming = true;
      await component.sendMessage({ payload: 'summarize this', displayText: 'summarize this' });
      expect(chatState.activeStore().stagedTranscript()?.markdown).toBe('# Meeting transcript');
    });

    it('marks the composer while a transcript is staged', async () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await stage();
      fixture.detectChanges();
      expect(
        fixture.nativeElement.querySelector('[data-testid="composer-transcript"]')
      ).toBeTruthy();
    });

    it('a mount-time tab-draft restore does not clobber a staged transcript prompt', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();
      await fixture.whenStable();

      await stage();
      const stagedPrompt = chatState.activeStore().composerPromptDraft();
      expect(stagedPrompt).not.toBe('');

      fixture.destroy();

      const fixture2 = TestBed.createComponent(ChatComponent);
      const component2 = fixture2.componentInstance;
      await component2.ngOnInit();
      fixture2.detectChanges();
      await fixture2.whenStable();

      const composer2 = fixture2.debugElement.query(By.directive(ComposerComponent))
        .componentInstance as ComposerComponent;
      expect(composer2.text.value).toBe(stagedPrompt);

      fixture2.destroy();
    });

    describe('with chat tabs', () => {
      function transcriptChip(): Element | null {
        return fixture.nativeElement.querySelector('[data-testid="composer-transcript"]');
      }

      async function render(): Promise<void> {
        fixture.detectChanges();
        await fixture.whenStable();
        fixture.detectChanges();
      }

      beforeEach(async () => {
        setProject('test');
        projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
        await component.ngOnInit();
        await render();
      });

      it('attaches to a new active tab and leaves the open conversation as it is', async () => {
        const tab1 = chatState.activeTabId();
        chatState._setState({
          messages: [
            { role: 'user', blocks: [{ type: 'text', content: 'earlier' }], timestamp: 1 },
          ],
        });

        await stage('new-chat');
        await render();

        expect(chatState.tabs().size).toBe(2);
        expect(chatState.activeTabId()).not.toBe(tab1);
        expect(composerOf(fixture).text.value).toMatch(/^Attached is a meeting transcript\./);
        expect(transcriptChip()).toBeTruthy();
        const store1 = chatState.tabs().get(tab1)!;
        expect(store1.messagesFromState()).toHaveLength(1);
        expect(store1.stagedTranscript()).toBeNull();
      });

      it('sends no transcript from another tab and still shows it back in its own tab', async () => {
        const tab1 = chatState.activeTabId();
        await stage('new-chat');
        const tab2 = chatState.activeTabId();
        await render();

        chatState.activateTab(tab1);
        await render();
        expect(transcriptChip()).toBeNull();
        expect(composerOf(fixture).text.value).toBe('');
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');
        invokeSpy.mockResolvedValue(undefined);
        await component.sendMessage({ payload: 'hello', displayText: 'hello' });
        expect(invokeSpy).toHaveBeenCalledWith('send_message', {
          blocks: [{ type: 'text', text: 'hello' }],
          displayText: 'hello',
          tabId: tab1,
        });

        chatState.activateTab(tab2);
        await render();
        expect(chatState.activeStore().stagedTranscript()?.markdown).toBe('# Meeting transcript');
        expect(transcriptChip()).toBeTruthy();
        expect(composerOf(fixture).text.value).toMatch(/^Attached is a meeting transcript\./);
      });

      it('unstages only the transcript a send took, not one staged while it was in flight', async () => {
        await stage();
        const store = chatState.activeStore();
        const sendGate = createDeferred<void>();
        vi.spyOn(chatState, 'sendMessage').mockImplementation(() => sendGate.promise);

        const sending = component.sendMessage({ payload: 'first', displayText: 'first' });
        const newer = { markdown: '# Newer meeting', name: 'Newer' };
        store.stageTranscript(newer);
        sendGate.resolve();
        await sending;

        expect(store.stagedTranscript()).toBe(newer);
      });

      it('unstages only the transcript a queued send took, not one staged while it was in flight', async () => {
        await stage();
        const store = chatState.activeStore();
        const queueGate = createDeferred<string | null>();
        vi.spyOn(chatState, 'queueMessage').mockImplementation(() => queueGate.promise);

        const queuing = component.onQueueRequested('first');
        const newer = { markdown: '# Newer meeting', name: 'Newer' };
        store.stageTranscript(newer);
        queueGate.resolve(null);
        await queuing;

        expect(store.stagedTranscript()).toBe(newer);
      });

      it('unpins and applies the prompt only in the tab on screen', async () => {
        const tab1 = chatState.activeTabId();
        await stage('current-chat');
        await stage('new-chat');
        const tab2 = chatState.activeTabId();
        const store1 = chatState.tabs().get(tab1)!;
        const store2 = chatState.tabs().get(tab2)!;
        await render();

        expect(store2.composerPromptDraft()).toBe('');
        expect(store1.composerPromptDraft()).not.toBe('');
        composerOf(fixture).transcriptDetached.emit();
        expect(store2.stagedTranscript()).toBeNull();
        expect(store1.stagedTranscript()?.markdown).toBe('# Meeting transcript');

        chatState.activateTab(tab1);
        await render();
        expect(composerOf(fixture).text.value).toMatch(/^Attached is a meeting transcript\./);
        expect(store1.composerPromptDraft()).toBe('');
        expect(transcriptChip()).toBeTruthy();
      });
    });
  });

  describe('composer integration', () => {
    beforeEach(() => {
      setProject('test');
    });

    it('mounts app-composer when a live session is active', async () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('app-composer')).toBeTruthy();
    });

    it('hands the composer the live session-start block, not a rendered copy', () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      fixture.detectChanges();
      const composer = fixture.debugElement.query(By.directive(ComposerComponent));
      expect(composer.componentInstance.sendBlocked()).toBe(
        chatState.sessionStartInFlightFromState
      );

      const endStartingSession = chatState.beginStartingSession();
      expect(composer.componentInstance.sendBlocked()()).toBe(true);

      endStartingSession();
      expect(composer.componentInstance.sendBlocked()()).toBe(false);
    });

    it('hands the composer whether a chat session is on its way', async () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      fixture.detectChanges();
      const composer = fixture.debugElement.query(By.directive(ComposerComponent));
      await vi.waitFor(() => {
        fixture.detectChanges();
        expect(composer.componentInstance.sessionAwaited()).toBe(false);
      });

      const endStartingSession = chatState.beginStartingSession();
      fixture.detectChanges();
      expect(composer.componentInstance.sessionAwaited()).toBe(true);

      endStartingSession();
      fixture.detectChanges();
      expect(composer.componentInstance.sessionAwaited()).toBe(false);
    });

    it('binds composerContextLabel to the composer contextLabel input, formatted from session stats', () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      chatState._setState({
        sessionStats: {
          session_id: 's1',
          total_cost: 0,
          context_window_size: 200000,
          total_output_tokens: 0,
        },
      });
      fixture.detectChanges();

      expect(component.composerContextLabel()).toBe('200k');
      const composer = fixture.debugElement.query(By.directive(ComposerComponent));
      expect(composer.componentInstance.contextLabel()).toBe('200k');
    });

    it('leaves contextLabel empty when the context window is unknown (local model)', () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      chatState._setState({
        sessionStats: {
          session_id: 's1',
          total_cost: 0,
          context_window_size: null,
          total_output_tokens: 0,
        },
      });
      fixture.detectChanges();

      expect(component.composerContextLabel()).toBe('');
    });
  });

  describe('onQuestionAnswered', () => {
    it('calls submitAnswer with the correct tool ID, slot index, and value', async () => {
      chatState.handleStreamChunk({
        chunk_type: 'AskUserQuestion',
        data: {
          tool_id: 'test-tool',
          questions: [
            {
              question: 'Pick one',
              header: '',
              options: [{ label: 'A', value: 'a' }],
              multi_select: false,
            },
          ],
          current_index: 0,
        },
      });

      const answerSpy = vi.spyOn(chatState, 'submitAnswer').mockResolvedValue();

      await component.onQuestionAnswered({
        toolId: 'test-tool',
        questionIdx: 0,
        value: 'answer1',
      });

      expect(answerSpy).toHaveBeenCalledWith('test-tool', 0, 'answer1');
    });
  });

  describe('loadConversations', () => {
    it('patches a loaded row with the title the backend announces', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_conversations') {
          return [
            { session_id: 's1', timestamp: null, title: null, preview: 'napraw', message_count: 2 },
            { session_id: 's2', timestamp: null, title: 'Inna', preview: 'x', message_count: 2 },
          ];
        }
        return undefined;
      };
      await chatState.init();
      await component.loadConversations();

      mockTauri.dispatchEvent(CHAT_TITLE_CHANGED_EVENT, {
        project: 'test',
        tab_id: chatState.activeTabId(),
        session_id: 's1',
        title: 'Auth login fix',
      });
      TestBed.tick();

      expect(component.conversations.map((c) => c.title)).toEqual(['Auth login fix', 'Inna']);
    });

    it('calls backend with active project and sets conversations', async () => {
      const mockConversations = [
        {
          session_id: 's1',
          timestamp: '2026-03-06T10:00:00Z',
          title: null,
          preview: 'Hello',
          message_count: 3,
        },
      ];
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_conversations') return mockConversations;
        return undefined;
      };

      await component.loadConversations();

      expect(component.conversations).toEqual(mockConversations);
      expect(component.historyLoading).toBe(false);
    });

    it('handles missing active project by setting empty conversations', async () => {
      setProject(null);

      await component.loadConversations();

      expect(component.conversations).toEqual([]);
    });

    it('sets historyError on backend failure', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_conversations') throw new Error('network error');
        return undefined;
      };

      await component.loadConversations();

      expect(component.historyError).toContain('Failed to load conversations');
      expect(component.conversations).toEqual([]);
      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.stringContaining('loadConversations failed: Error: network error')
      );
    });

    it('sets historyLoading while loading', async () => {
      setProject('test');
      let capturedLoading = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_conversations') {
          capturedLoading = component.historyLoading;
          return [];
        }
        return undefined;
      };

      await component.loadConversations();

      expect(capturedLoading).toBe(true);
      expect(component.historyLoading).toBe(false);
    });
  });

  describe('resume decider lifecycle', () => {
    it('ngOnInit registers a resume decider function on the service', async () => {
      const setSpy = vi.spyOn(chatState, 'setResumeDecider');
      await component.ngOnInit();
      const last = setSpy.mock.calls[setSpy.mock.calls.length - 1]?.[0];
      expect(typeof last).toBe('function');
    });

    it('ngOnDestroy clears the resume decider so the service auto-resumes while unmounted', async () => {
      await component.ngOnInit();
      const setSpy = vi.spyOn(chatState, 'setResumeDecider');
      component.ngOnDestroy();
      expect(setSpy).toHaveBeenCalledWith(null);
    });
  });

  describe('chat view presence', () => {
    it('tells the chat state the view is open from construction until it is destroyed', () => {
      const setOpen = vi.spyOn(chatState, 'setChatViewOpen');
      fixture.destroy();
      expect(setOpen).toHaveBeenLastCalledWith(false);

      const next = TestBed.createComponent(ChatComponent);
      expect(setOpen).toHaveBeenLastCalledWith(true);

      next.destroy();
      expect(setOpen).toHaveBeenLastCalledWith(false);
    });
  });

  describe('resumeConversation', () => {
    it('calls resume_conversation and closes the sidebar', async () => {
      setProject('test');
      uiState.toggleSidebar();
      const invokeCalls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        invokeCalls.push(cmd);
        return undefined;
      };

      await component.resumeConversation('s1');

      expect(invokeCalls).toContain('resume_conversation');
      expect(component.showHistory).toBe(false);
    });

    it('shows error message when resume fails', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'resume_conversation') throw new Error('container not running');
        return undefined;
      };

      await component.resumeConversation('s1');

      const lastMsg = chatState.messages[chatState.messages.length - 1];
      expect(lastMsg.role).toBe('assistant');
      expect(lastMsg.blocks[0].type).toBe('error');
      expect((lastMsg.blocks[0] as { type: 'error'; content: string }).content).toContain(
        'Failed to resume session'
      );
    });

    it('does not leave the failed session marked active', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'resume_conversation') throw new Error('container not running');
        return undefined;
      };

      await component.resumeConversation('11111111-1111-1111-1111-111111111111');

      expect(component.currentViewSessionId).toBeNull();
    });

    it('asks for the sign-in when a resume is refused without one', async () => {
      setProject('test');

      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_chat_pair') return makeRunningPair('anthropic_oauth');
        if (cmd === 'resume_conversation')
          throw new Error('Claude is not authenticated. Please authenticate first.');
        return undefined;
      };

      await component.resumeConversation('s1');
      expect(chatState.activeStore().signInNeeded()).toMatchObject({
        configurationId: 'anthropic_oauth',
        sessionId: 's1',
      });
    });
  });

  describe('deleteConversation', () => {
    it('calls delete_conversation and removes the row locally', async () => {
      setProject('test');
      component.conversations = [
        { session_id: 's1', timestamp: null, title: null, preview: 'a', message_count: 1 },
        { session_id: 's2', timestamp: null, title: null, preview: 'b', message_count: 1 },
      ];
      const calls: { cmd: string; args: unknown }[] = [];
      mockTauri.invokeHandler = async (cmd: string, args: unknown) => {
        calls.push({ cmd, args });
        return undefined;
      };

      await component.deleteConversation('s1');

      expect(calls).toContainEqual({
        cmd: 'delete_conversation',
        args: { project: 'test', sessionId: 's1' },
      });
      expect(component.conversations.map((c) => c.session_id)).toEqual(['s2']);
    });

    it('does nothing when no active project', async () => {
      setProject(null);
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      await component.deleteConversation('s1');
      expect(invokeSpy).not.toHaveBeenCalled();
    });

    it('sets historyError when backend fails and keeps the row', async () => {
      setProject('test');
      component.conversations = [
        { session_id: 's1', timestamp: null, title: null, preview: 'a', message_count: 1 },
      ];
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'delete_conversation') throw new Error('io error');
        return undefined;
      };

      await component.deleteConversation('s1');

      expect(component.historyError).toContain('Failed to delete conversation');
      expect(component.conversations.length).toBe(1);
      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.stringContaining('deleteConversation failed: Error: io error')
      );
    });

    it('resets live chat when deleting the active session', async () => {
      setProject('test');
      chatState._setState({
        messages: [],
        currentBlocks: [],
        sessionStats: {
          session_id: 's1',
          total_cost: 0,
          context_window_size: null,
          total_output_tokens: 0,
        },
      });
      component.conversations = [
        { session_id: 's1', timestamp: null, title: null, preview: 'a', message_count: 1 },
      ];
      const resetSpy = vi.spyOn(chatState, 'resetForNewConversation');
      mockTauri.invokeHandler = async () => undefined;

      await component.deleteConversation('s1');

      expect(resetSpy).toHaveBeenCalled();
      expect(component.conversations).toEqual([]);
    });

    it('clears the durable restart-resume id when deleting that session even if it is not the viewed one', async () => {
      setProject('test');
      chatState.seedSessionId('s-old');
      chatState._setState({
        sessionStats: {
          session_id: 's-live',
          total_cost: 0,
          context_window_size: null,
          total_output_tokens: 0,
        },
      });
      expect(chatState.lastKnownSessionId).toBe('s-old');
      component.conversations = [
        { session_id: 's-old', timestamp: null, title: null, preview: 'a', message_count: 1 },
      ];
      const resetSpy = vi.spyOn(chatState, 'resetForNewConversation');
      mockTauri.invokeHandler = async () => undefined;

      await component.deleteConversation('s-old');

      expect(chatState.lastKnownSessionId).toBeNull();
      expect(resetSpy).not.toHaveBeenCalled();
      expect(component.conversations).toEqual([]);
    });
  });

  describe('newConversation', () => {
    it('resets all state and re-initialises without a dialog when the tab is empty', async () => {
      chatState._setState({ messages: [], currentBlocks: [] });
      chatState.isStreaming = false;
      uiState.toggleSidebar();
      uiState.toggleMemory();

      await component.newConversation();

      expect(chatState.messages).toEqual([]);
      expect(chatState.isStreaming).toBe(false);
      expect(chatState.currentBlocks).toEqual([]);
      expect(component.showHistory).toBe(false);
      expect(component.showMemory).toBe(false);
      expect(chatState.activeStore().restartAsked()).toBe(false);
    });

    it('shows the confirmation instead of resetting when idle with conversation content', async () => {
      chatState._setState({
        messages: [{ role: 'user', blocks: [{ type: 'text', content: 'old' }], timestamp: 1 }],
        currentBlocks: [],
      });
      chatState.isStreaming = false;

      await component.newConversation();

      expect(chatState.activeStore().restartAsked()).toBe(true);
      fixture.detectChanges();
      expect(document.body.textContent).toContain('The current conversation will be discarded.');
      expect(chatState.messages).toHaveLength(1);
    });

    it('confirming the idle-conversation dialog resets all state', async () => {
      chatState._setState({
        messages: [{ role: 'user', blocks: [{ type: 'text', content: 'old' }], timestamp: 1 }],
        currentBlocks: [],
      });
      chatState.isStreaming = false;
      uiState.toggleSidebar();
      uiState.toggleMemory();

      await component.newConversation();
      await component.onRestartConfirm();

      expect(chatState.activeStore().restartAsked()).toBe(false);
      expect(chatState.messages).toEqual([]);
      expect(component.showHistory).toBe(false);
      expect(component.showMemory).toBe(false);
    });
  });

  describe('find request channel (⌘F)', () => {
    function renderReadyChat(): void {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      fixture.detectChanges();
    }

    it('does not open the bar on initial render', () => {
      renderReadyChat();
      expect(chatState.activeStore().find().open).toBe(false);
      expect(component.findFocusRequest()).toBe(0);
    });

    it('opens the active tab bar with its last query and asks the list to focus it', async () => {
      renderReadyChat();
      chatState.activeStore().find.update((s) => ({ ...s, query: 'earlier', current: 1 }));

      uiState.requestFind();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(chatState.activeStore().find()).toMatchObject({
        open: true,
        query: 'earlier',
        current: 1,
      });
      expect(component.findFocusRequest()).toBe(1);
      expect(fixture.nativeElement.querySelector('[data-testid="chat-find-bar"]')).not.toBeNull();
    });

    it('takes the selection the message list reports as the query', async () => {
      renderReadyChat();
      const list = fixture.debugElement.query(By.directive(ChatMessageListComponent))
        .componentInstance as ChatMessageListComponent;
      vi.spyOn(list, 'selectedText').mockReturnValue('needle');

      uiState.requestFind();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(chatState.activeStore().find()).toMatchObject({ open: true, query: 'needle' });
    });

    it('keeps the last query when the list reports no selection', async () => {
      renderReadyChat();
      chatState.activeStore().find.update((s) => ({ ...s, query: 'kept' }));
      const list = fixture.debugElement.query(By.directive(ChatMessageListComponent))
        .componentInstance as ChatMessageListComponent;
      vi.spyOn(list, 'selectedText').mockReturnValue('');

      uiState.requestFind();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(chatState.activeStore().find()).toMatchObject({ open: true, query: 'kept' });
    });

    it('a second ⌘F while open bumps the focus request again without closing', async () => {
      renderReadyChat();
      uiState.requestFind();
      fixture.detectChanges();
      await fixture.whenStable();
      uiState.requestFind();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(chatState.activeStore().find().open).toBe(true);
      expect(component.findFocusRequest()).toBe(2);
    });

    it('closing the bar hides it, keeps the query and hands the focus back to the composer', async () => {
      renderReadyChat();
      chatState.activeStore().openFind('kept');
      fixture.detectChanges();
      const focus = vi.spyOn(composerOf(fixture), 'focusInput');

      component.onFindClosed();
      fixture.detectChanges();

      expect(chatState.activeStore().find()).toMatchObject({ open: false, query: 'kept' });
      expect(fixture.nativeElement.querySelector('[data-testid="chat-find-bar"]')).toBeNull();
      expect(focus).toHaveBeenCalledTimes(1);
    });

    it('a state the list reports lands on the active tab store', () => {
      renderReadyChat();
      chatState.activeStore().openFind();
      fixture.detectChanges();
      const list = fixture.debugElement.query(By.directive(ChatMessageListComponent))
        .componentInstance as ChatMessageListComponent;

      list.onFindQuery('typed');

      expect(chatState.activeStore().find()).toMatchObject({ open: true, query: 'typed' });
    });
  });

  describe('restart request channel (⌘R shares the plus button code path)', () => {
    it('does not call newConversation on initial render (no spurious restart)', () => {
      const spy = vi.spyOn(component, 'newConversation');
      fixture.detectChanges();
      expect(spy).not.toHaveBeenCalled();
    });

    it('calls newConversation when UiStateService.requestRestart fires', async () => {
      fixture.detectChanges();
      const spy = vi.spyOn(component, 'newConversation');

      uiState.requestRestart();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(spy).toHaveBeenCalledTimes(1);
    });

    it('calls newConversation again on a second request', async () => {
      fixture.detectChanges();
      const spy = vi.spyOn(component, 'newConversation');

      uiState.requestRestart();
      fixture.detectChanges();
      await fixture.whenStable();
      uiState.requestRestart();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(spy).toHaveBeenCalledTimes(2);
    });

    it('⌘R on an idle conversation shows the dialog; confirming performs the plus-button reset', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      chatState._setState({
        messages: [{ role: 'user', blocks: [{ type: 'text', content: 'old' }], timestamp: 1 }],
        currentBlocks: [],
      });
      chatState.isStreaming = false;
      uiState.toggleSidebar();
      uiState.toggleMemory();

      uiState.requestRestart();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(chatState.activeStore().restartAsked()).toBe(true);
      expect(chatState.messages).toHaveLength(1);

      await component.onRestartConfirm();

      expect(chatState.messages).toEqual([]);
      expect(chatState.isStreaming).toBe(false);
      expect(component.showHistory).toBe(false);
      expect(component.showMemory).toBe(false);
    });
  });

  describe('mid-stream restart confirmation', () => {
    beforeEach(async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();
      chatState.isStreaming = true;
      chatState._setState({
        messages: [{ role: 'user', blocks: [{ type: 'text', content: 'old' }], timestamp: 1 }],
        currentBlocks: [{ type: 'text', content: 'stream' }],
      });
    });

    it('shows the confirmation modal instead of resetting when the plus button is clicked mid-stream', async () => {
      await component.newConversation();

      expect(chatState.activeStore().restartAsked()).toBe(true);
      expect(chatState.messages).toHaveLength(1);
      expect(chatState.isStreaming).toBe(true);
    });

    it('shows the confirmation modal instead of resetting when ⌘R fires mid-stream', async () => {
      uiState.requestRestart();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(chatState.activeStore().restartAsked()).toBe(true);
      expect(chatState.messages).toHaveLength(1);
      expect(chatState.isStreaming).toBe(true);
    });

    it('renders the confirm dialog with the expected wording', async () => {
      await component.newConversation();
      fixture.detectChanges();

      const overlay = document.querySelector('[data-testid="restart-confirm-overlay"]');
      expect(overlay).toBeTruthy();
      expect(document.querySelector('[data-testid="modal-title"]')?.textContent?.trim()).toBe(
        'Restart conversation?'
      );
      expect(overlay?.textContent).toContain('The response in progress will be discarded.');
      expect(document.querySelector('[data-testid="restart-confirm-restart"]')).toBeTruthy();
      expect(document.querySelector('[data-testid="restart-confirm-cancel"]')).toBeTruthy();
    });

    it('confirming the modal performs the reset', async () => {
      await component.newConversation();
      expect(chatState.activeStore().restartAsked()).toBe(true);

      await component.onRestartConfirm();

      expect(chatState.activeStore().restartAsked()).toBe(false);
      expect(chatState.messages).toEqual([]);
      expect(chatState.isStreaming).toBe(false);
    });

    it('cancelling the modal performs no reset', async () => {
      await component.newConversation();
      expect(chatState.activeStore().restartAsked()).toBe(true);

      component.onRestartCancel();

      expect(chatState.activeStore().restartAsked()).toBe(false);
      expect(chatState.messages).toHaveLength(1);
      expect(chatState.isStreaming).toBe(true);
    });

    it('dismissing the dialog (closed output) performs no reset', async () => {
      await component.newConversation();
      fixture.detectChanges();

      const overlay = fixture.debugElement.query(By.directive(ModalOverlayComponent));
      overlay.triggerEventHandler('closed', undefined);

      expect(chatState.activeStore().restartAsked()).toBe(false);
      expect(chatState.messages).toHaveLength(1);
      expect(chatState.isStreaming).toBe(true);
    });
  });

  describe('toggleHistory', () => {
    it('toggles showHistory boolean', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_conversations') return [];
        return undefined;
      };

      expect(component.showHistory).toBe(false);
      component.toggleHistory();
      expect(component.showHistory).toBe(true);
      component.toggleHistory();
      expect(component.showHistory).toBe(false);
    });
  });

  describe('toggleMemory', () => {
    it('toggles showMemory boolean', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_project_memory') return 'memory content';
        return undefined;
      };

      expect(component.showMemory).toBe(false);
      component.toggleMemory();
      expect(component.showMemory).toBe(true);
      component.toggleMemory();
      expect(component.showMemory).toBe(false);
    });
  });

  describe('loadProjectMemory', () => {
    it('logs error on failure', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_project_memory') throw new Error('disk failure');
        return undefined;
      };

      await component.loadProjectMemory();

      expect(component.projectMemory).toBe('');
      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.stringContaining('loadProjectMemory failed: Error: disk failure')
      );
    });

    it('sets projectMemory on success', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_project_memory') return '# Project Memory\nSome content';
        return undefined;
      };

      await component.loadProjectMemory();

      expect(component.projectMemory).toBe('# Project Memory\nSome content');
    });

    it('sets empty string on backend failure without throwing', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_project_memory') throw new Error('file not found');
        return undefined;
      };

      await component.loadProjectMemory();

      expect(component.projectMemory).toBe('');
    });

    it('sets empty string when no active project', async () => {
      setProject(null);

      await component.loadProjectMemory();

      expect(component.projectMemory).toBe('');
    });

    it('surfaces user-facing memoryError on backend failure (parity with historyError)', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_project_memory') throw new Error('disk failure');
        return undefined;
      };

      await component.loadProjectMemory();

      expect(component.memoryError).toContain('Failed to load memory');
      expect(component.memoryError).toContain('disk failure');
    });

    it('clears memoryError on a subsequent successful load', async () => {
      setProject('test');
      let shouldFail = true;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_project_memory') {
          if (shouldFail) throw new Error('first failure');
          return '# recovered';
        }
        return undefined;
      };

      await component.loadProjectMemory();
      expect(component.memoryError).not.toBe('');

      shouldFail = false;
      await component.loadProjectMemory();

      expect(component.memoryError).toBe('');
      expect(component.projectMemory).toBe('# recovered');
    });

    it('does not set memoryError when no active project', async () => {
      setProject(null);
      component.memoryError = 'stale';

      await component.loadProjectMemory();

      expect(component.memoryError).toBe('');
    });
  });

  describe('onLinkClick', () => {
    it('opens https links via open_url and prevents default', () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke').mockResolvedValue(undefined);
      const anchor = document.createElement('a');
      anchor.setAttribute('href', 'https://example.com');
      const event = new MouseEvent('click', { bubbles: true });
      Object.defineProperty(event, 'target', { value: anchor });
      const preventSpy = vi.spyOn(event, 'preventDefault');

      component.onLinkClick(event);

      expect(preventSpy).toHaveBeenCalled();
      expect(invokeSpy).toHaveBeenCalledWith('open_url', { url: 'https://example.com' });
    });

    it('opens http links via open_url', () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke').mockResolvedValue(undefined);
      const anchor = document.createElement('a');
      anchor.setAttribute('href', 'http://example.com');
      const event = new MouseEvent('click', { bubbles: true });
      Object.defineProperty(event, 'target', { value: anchor });

      component.onLinkClick(event);

      expect(invokeSpy).toHaveBeenCalledWith('open_url', { url: 'http://example.com' });
    });

    it('ignores clicks on non-link elements', () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke').mockResolvedValue(undefined);
      const span = document.createElement('span');
      const event = new MouseEvent('click', { bubbles: true });
      Object.defineProperty(event, 'target', { value: span });
      const preventSpy = vi.spyOn(event, 'preventDefault');

      component.onLinkClick(event);

      expect(preventSpy).not.toHaveBeenCalled();
      expect(invokeSpy).not.toHaveBeenCalled();
    });

    it('ignores links without href', () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke').mockResolvedValue(undefined);
      const anchor = document.createElement('a');
      const event = new MouseEvent('click', { bubbles: true });
      Object.defineProperty(event, 'target', { value: anchor });

      component.onLinkClick(event);

      expect(invokeSpy).not.toHaveBeenCalled();
    });

    it('blocks scheme-less hrefs without opening anything', () => {
      for (const href of ['/workspace/a.md', 'a.md', './a.md', '../up', '//host/x', '']) {
        const invokeSpy = vi.spyOn(mockTauri, 'invoke').mockResolvedValue(undefined);
        const anchor = document.createElement('a');
        anchor.setAttribute('href', href);
        const event = new MouseEvent('click', { bubbles: true, cancelable: true });
        Object.defineProperty(event, 'target', { value: anchor });

        component.onLinkClick(event);

        expect(event.defaultPrevented).toBe(true);
        expect(invokeSpy).not.toHaveBeenCalled();
        invokeSpy.mockRestore();
      }
    });

    it('leaves in-page fragment links to the WebView', () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke').mockResolvedValue(undefined);
      const anchor = document.createElement('a');
      anchor.setAttribute('href', '#fn-1');
      const event = new MouseEvent('click', { bubbles: true, cancelable: true });
      Object.defineProperty(event, 'target', { value: anchor });

      component.onLinkClick(event);

      expect(event.defaultPrevented).toBe(false);
      expect(invokeSpy).not.toHaveBeenCalled();
    });

    it('handles clicks on elements inside a link (bubbling)', () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke').mockResolvedValue(undefined);
      const anchor = document.createElement('a');
      anchor.setAttribute('href', 'https://example.com/docs');
      const code = document.createElement('code');
      anchor.appendChild(code);
      const event = new MouseEvent('click', { bubbles: true });
      Object.defineProperty(event, 'target', { value: code });
      const preventSpy = vi.spyOn(event, 'preventDefault');

      component.onLinkClick(event);

      expect(preventSpy).toHaveBeenCalled();
      expect(invokeSpy).toHaveBeenCalledWith('open_url', { url: 'https://example.com/docs' });
    });

    it('blocks dangerous schemes without navigating or opening', () => {
      for (const href of [
        'data:text/html,<script>alert(1)</script>',
        'vbscript:msgbox(1)',
        'javascript:alert(1)',
        'file:///etc/passwd',
      ]) {
        const invokeSpy = vi.spyOn(mockTauri, 'invoke').mockResolvedValue(undefined);
        const anchor = document.createElement('a');
        anchor.setAttribute('href', href);
        const event = new MouseEvent('click', { bubbles: true });
        Object.defineProperty(event, 'target', { value: anchor });
        const preventSpy = vi.spyOn(event, 'preventDefault');

        component.onLinkClick(event);

        expect(preventSpy).toHaveBeenCalled();
        expect(invokeSpy).not.toHaveBeenCalled();
        invokeSpy.mockRestore();
      }
    });

    it('treats scheme case-insensitively (uppercase HTTPS opens externally)', () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke').mockResolvedValue(undefined);
      const anchor = document.createElement('a');
      anchor.setAttribute('href', 'HTTPS://example.com/x');
      const event = new MouseEvent('click', { bubbles: true });
      Object.defineProperty(event, 'target', { value: anchor });

      component.onLinkClick(event);

      expect(invokeSpy).toHaveBeenCalledWith('open_url', { url: 'HTTPS://example.com/x' });
    });
  });

  describe('history of the active tab project', () => {
    it('reloads conversations when a tab of another project becomes active while history is open', async () => {
      setProject('test');
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_conversations') return [];
        if (cmd === 'list_projects')
          return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
        if (cmd === 'get_bundle_reconcile_state')
          return {
            phase: 'done',
            in_progress: false,
            last_error: null,
            pending_running_projects: [],
            applied_bundle_id: null,
          };
        if (cmd === 'check_containers_running') return true;
        if (cmd === 'start_chat') return undefined;
        return undefined;
      };

      await projectState.init();
      await component.ngOnInit();
      uiState.toggleSidebar();
      component.conversations = [
        {
          session_id: 's1',
          timestamp: '2026-03-06T10:00:00Z',
          title: null,
          preview: 'old',
          message_count: 1,
        },
      ];

      const newConversations = [
        {
          session_id: 's2',
          timestamp: '2026-03-07T10:00:00Z',
          title: null,
          preview: 'new',
          message_count: 2,
        },
      ];
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_conversations') return newConversations;
        return undefined;
      };

      await chatState.openTab('other-project');
      await fixture.whenStable();
      await vi.waitFor(() => expect(component.conversations).toEqual(newConversations));

      expect(component.conversations).toEqual(newConversations);
    });

    it('cleans up project ready listener on destroy', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_projects')
          return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
        if (cmd === 'get_bundle_reconcile_state')
          return {
            phase: 'done',
            in_progress: false,
            last_error: null,
            pending_running_projects: [],
            applied_bundle_id: null,
          };
        if (cmd === 'check_containers_running') return true;
        if (cmd === 'start_chat') return undefined;
        return undefined;
      };

      await projectState.init();
      await component.ngOnInit();

      expect(
        (component as unknown as { unsubProjectReady: unknown })['unsubProjectReady']
      ).not.toBeNull();

      component.ngOnDestroy();

      expect(
        (component as unknown as { unsubProjectReady: unknown })['unsubProjectReady']
      ).toBeNull();
    });
  });

  describe('state persistence', () => {
    it('ChatStateService is a singleton — state survives component recreation', () => {
      chatState._setState({
        messages: [
          {
            role: 'user',
            blocks: [{ type: 'text', content: 'persisted' }],
            timestamp: 1,
          },
        ],
      });

      fixture.destroy();
      const fixture2 = TestBed.createComponent(ChatComponent);
      const component2 = fixture2.componentInstance;

      expect(component2.chat.messages).toHaveLength(1);
      expect(component2.chat.messages[0].blocks[0]).toEqual({ type: 'text', content: 'persisted' });
      fixture2.destroy();
    });
  });

  describe('Stop button and ESC handler', () => {
    beforeEach(() => {
      setProject('test');
    });

    it('shows Stop button when streaming, hides it when idle', () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      chatState.isStreaming = false;
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="chat-stop"]')).toBeNull();
      expect(fixture.nativeElement.querySelector('app-composer')).toBeTruthy();

      chatState.isStreaming = true;
      chatState.activeStore()['notifyChange']();
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="chat-stop"]')).toBeTruthy();
      expect(fixture.nativeElement.querySelector('app-composer')).toBeTruthy();
    });

    it('clicking Stop calls stopConversation', () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      const spy = vi.spyOn(chatState, 'stopConversation').mockResolvedValue();
      chatState.isStreaming = true;
      chatState.activeStore()['notifyChange']();
      fixture.detectChanges();
      fixture.nativeElement.querySelector('[data-testid="chat-stop"]').click();
      expect(spy).toHaveBeenCalledTimes(1);
    });

    it('pressing ESC while streaming calls stopConversation', () => {
      const spy = vi.spyOn(chatState, 'stopConversation').mockResolvedValue();
      chatState.isStreaming = true;
      fixture.detectChanges();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
      expect(spy).toHaveBeenCalledTimes(1);
    });

    it('pressing ESC already handled by an open dialog does not stop the conversation', () => {
      const spy = vi.spyOn(chatState, 'stopConversation').mockResolvedValue();
      chatState.isStreaming = true;
      fixture.detectChanges();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
      expect(spy).toHaveBeenCalledTimes(1);
      spy.mockClear();

      const handled = new KeyboardEvent('keydown', { key: 'Escape', cancelable: true });
      handled.preventDefault();
      document.dispatchEvent(handled);
      expect(spy).not.toHaveBeenCalled();
    });

    it('pressing ESC while idle does nothing', () => {
      const spy = vi.spyOn(chatState, 'stopConversation').mockResolvedValue();
      chatState.isStreaming = false;
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
      expect(spy).not.toHaveBeenCalled();
    });

    it('pressing ESC does not stop when an unanswered ask_user block is active', () => {
      const spy = vi.spyOn(chatState, 'stopConversation').mockResolvedValue();
      chatState.isStreaming = true;
      chatState._setState({
        currentBlocks: [
          {
            type: 'ask_user',
            question: {
              tool_id: 't1',
              questions: [{ question: 'q?', header: '', options: [], multi_select: false }],
              current_index: 0,
              answers: [null],
            },
          },
        ],
      });
      chatState.activeStore()['notifyChange']();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
      expect(spy).not.toHaveBeenCalled();
    });

    it('Stop button still stops when an unanswered ask_user block is active', () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      const spy = vi.spyOn(chatState, 'stopConversation').mockResolvedValue();
      chatState.isStreaming = true;
      chatState._setState({
        currentBlocks: [
          {
            type: 'ask_user',
            question: {
              tool_id: 't1',
              questions: [{ question: 'q?', header: '', options: [], multi_select: false }],
              current_index: 0,
              answers: [null],
            },
          },
        ],
      });
      chatState.activeStore()['notifyChange']();
      fixture.detectChanges();
      fixture.nativeElement.querySelector('[data-testid="chat-stop"]').click();
      expect(spy).toHaveBeenCalledTimes(1);
    });

    it('ngOnDestroy removes the ESC listener', () => {
      const spy = vi.spyOn(chatState, 'stopConversation').mockResolvedValue();
      fixture.destroy();
      chatState.isStreaming = true;
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
      expect(spy).not.toHaveBeenCalled();
    });
  });

  describe('work steps drawer', () => {
    const finishedTurn = {
      role: 'assistant' as const,
      timestamp: 7,
      meta: {},
      blocks: [
        {
          type: 'tool_use' as const,
          tool: {
            type: 'tool_use' as const,
            tool_id: 't1',
            tool_name: 'Read',
            tool_kind: 'read' as const,
            input: { kind: 'read' as const, file_path: '' },
            status: 'done' as const,
            result: 'ok',
            result_is_error: false as const,
          },
        },
      ],
    };

    function flush(): void {
      fixture.detectChanges();
      TestBed.tick();
      fixture.detectChanges();
    }

    const drawer = (): Element | null =>
      document.querySelector('[data-testid="work-steps-drawer"]');

    async function openDrawer(): Promise<void> {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      chatState._setState({ messages: [finishedTurn] });
      flush();
      (
        fixture.nativeElement.querySelector('[data-testid="work-steps-pill"]') as HTMLElement
      ).click();
      flush();
    }

    it('opens the drawer on a click of the pill', async () => {
      await openDrawer();
      expect(drawer()).not.toBeNull();
    });

    it('closes the drawer when the chat tab changes', async () => {
      await openDrawer();
      await chatState.openTabInCurrentProject();
      flush();
      expect(drawer()).toBeNull();
    });

    it('closes the drawer when another tab becomes active', async () => {
      await openDrawer();
      await chatState.openTabInCurrentProject();
      flush();
      expect(drawer()).toBeNull();
    });

    it('closes the drawer when another conversation is resumed', async () => {
      await openDrawer();
      vi.spyOn(chatState, 'resumeConversation').mockImplementation(async () => {
        chatState._setState({ messages: [{ ...finishedTurn, timestamp: 8 }] });
      });
      await component.resumeConversation('s1');
      flush();
      expect(drawer()).toBeNull();
    });

    it('closes the drawer when the conversation is reset', async () => {
      await openDrawer();
      chatState._setState({ messages: [] });
      await component.newConversation();
      flush();
      expect(drawer()).toBeNull();
    });

    it('keeps the drawer open on the same group when the live turn finishes', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      const toolBlock = finishedTurn.blocks[0];
      chatState.isStreaming = true;
      chatState._setState({ currentBlocks: [toolBlock] });
      chatState.activeStore()['notifyChange']();
      flush();
      (
        fixture.nativeElement.querySelector('[data-testid="work-steps-pill"]') as HTMLElement
      ).click();
      flush();
      expect(drawer()).not.toBeNull();

      chatState.isStreaming = false;
      chatState._setState({ currentBlocks: [], messages: [finishedTurn] });
      chatState.activeStore()['notifyChange']();
      flush();

      expect(drawer()).not.toBeNull();
    });

    const thinking = { type: 'thinking' as const, content: 'hm', collapsed: true };

    function setLive(blocks: unknown[], streaming: boolean): void {
      chatState.isStreaming = streaming;
      chatState._setState({ currentBlocks: blocks as never });
      chatState.activeStore()['notifyChange']();
      flush();
    }

    async function openLiveThinkingGroup(): Promise<void> {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      setLive([thinking], true);
      (
        fixture.nativeElement.querySelector('[data-testid="work-steps-pill"]') as HTMLElement
      ).click();
      flush();
    }

    it('does not expand a failed step when the pill of a running turn is clicked', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      const failed = {
        type: 'tool_use' as const,
        tool: {
          type: 'tool_use' as const,
          tool_id: 't9',
          tool_name: 'Bash',
          tool_kind: 'bash' as const,
          input: { kind: 'bash' as const, command: '' },
          status: 'error' as const,
          result: 'boom',
          result_is_error: true as const,
        },
      };
      setLive([failed], true);
      (
        fixture.nativeElement.querySelector('[data-testid="work-steps-pill"]') as HTMLElement
      ).click();
      flush();

      expect(drawer()).not.toBeNull();
      expect(document.querySelectorAll('[data-testid="tool-result"]')).toHaveLength(0);
    });

    it('keeps the drawer on a thinking-led group when its first tool call arrives and when the turn finishes', async () => {
      await openLiveThinkingGroup();
      expect(drawer()).not.toBeNull();

      setLive([thinking, finishedTurn.blocks[0]], true);
      expect(drawer()).not.toBeNull();
      expect(document.querySelectorAll('app-tool-block')).toHaveLength(1);

      chatState._setState({
        messages: [
          {
            role: 'assistant',
            timestamp: 9,
            meta: {},
            blocks: [thinking, finishedTurn.blocks[0], { type: 'text', content: 'done' }],
          },
        ],
      });
      setLive([], false);
      expect(drawer()).not.toBeNull();
      expect(document.querySelectorAll('app-tool-block')).toHaveLength(1);
    });

    it('keeps the drawer on a thinking-only group when the turn finishes', async () => {
      await openLiveThinkingGroup();

      chatState._setState({
        messages: [
          {
            role: 'assistant',
            timestamp: 9,
            meta: {},
            blocks: [thinking, { type: 'text', content: 'done' }],
          },
        ],
      });
      setLive([], false);

      expect(drawer()).not.toBeNull();
      expect(document.querySelectorAll('app-thinking-block')).toHaveLength(1);
    });

    it('does not reopen the drawer on the next turn once its group is gone', async () => {
      await openLiveThinkingGroup();
      chatState._setState({ messages: [] });
      setLive([], false);
      expect(drawer()).toBeNull();

      setLive([thinking], true);

      expect(drawer()).toBeNull();
    });

    it('closes the drawer on Escape without stopping a streaming turn', async () => {
      const stop = vi.spyOn(chatState, 'stopConversation').mockResolvedValue();
      await openDrawer();
      chatState.isStreaming = true;
      drawer()?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      flush();
      expect(drawer()).toBeNull();
      expect(stop).not.toHaveBeenCalled();
    });
  });

  describe('context-overflow dialog', () => {
    it('promptResumeOrFresh opens the dialog and resolves "resume" on confirm', async () => {
      const choice = component.promptResumeOrFresh(chatState.activeTabId());
      expect(component.contextOverflowOpen()).toBe(true);
      component.onContextOverflowResume();
      expect(component.contextOverflowOpen()).toBe(false);
      await expect(choice).resolves.toBe('resume');
    });

    it('promptResumeOrFresh resolves "fresh" when the user starts fresh', async () => {
      const choice = component.promptResumeOrFresh(chatState.activeTabId());
      component.onContextOverflowFresh();
      expect(component.contextOverflowOpen()).toBe(false);
      await expect(choice).resolves.toBe('fresh');
    });

    it('renders the confirm dialog HTML while open and hides it when closed', async () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      component.promptResumeOrFresh(chatState.activeTabId());
      fixture.detectChanges();
      expect(document.querySelector('[data-testid="context-overflow-overlay"]')).toBeTruthy();

      component.onContextOverflowFresh();
      fixture.detectChanges();
      expect(document.querySelector('[data-testid="context-overflow-overlay"]')).toBeNull();
    });

    it('ngOnDestroy resolves a pending dialog as "fresh" (no leak)', async () => {
      const choice = component.promptResumeOrFresh(chatState.activeTabId());
      component.ngOnDestroy();
      await expect(choice).resolves.toBe('fresh');
    });

    it('a second promptResumeOrFresh resolves the pending prior dialog as "fresh"', async () => {
      const first = component.promptResumeOrFresh(chatState.activeTabId());
      const second = component.promptResumeOrFresh(chatState.activeTabId());

      await expect(first).resolves.toBe('fresh');
      expect(component.contextOverflowOpen()).toBe(true);

      component.onContextOverflowResume();
      await expect(second).resolves.toBe('resume');
      expect(component.contextOverflowOpen()).toBe(false);
    });
  });

  describe('isLastAssistant', () => {
    it('returns false when there are no messages', () => {
      chatState.loadMessages([]);
      expect(component.isLastAssistant(0)).toBe(false);
    });

    it('returns true for the most recent assistant message', () => {
      chatState.loadMessages([
        { role: 'user', blocks: [{ type: 'text', content: 'hi' }], timestamp: 1 },
        { role: 'assistant', blocks: [{ type: 'text', content: 'A1' }], timestamp: 2 },
        { role: 'user', blocks: [{ type: 'text', content: 'next' }], timestamp: 3 },
        { role: 'assistant', blocks: [{ type: 'text', content: 'A2' }], timestamp: 4 },
      ]);
      expect(component.isLastAssistant(3)).toBe(true);
      expect(component.isLastAssistant(1)).toBe(false);
    });

    it('returns false for non-assistant rows even at the tail', () => {
      chatState.loadMessages([
        { role: 'assistant', blocks: [{ type: 'text', content: 'A1' }], timestamp: 1 },
        { role: 'user', blocks: [{ type: 'text', content: 'after' }], timestamp: 2 },
      ]);
      expect(component.isLastAssistant(0)).toBe(true);
      expect(component.isLastAssistant(1)).toBe(false);
    });

    it('returns false for every row when no assistant message exists', () => {
      chatState.loadMessages([
        { role: 'user', blocks: [{ type: 'text', content: 'q1' }], timestamp: 1 },
        { role: 'user', blocks: [{ type: 'text', content: 'q2' }], timestamp: 2 },
      ]);
      expect(component.isLastAssistant(0)).toBe(false);
      expect(component.isLastAssistant(1)).toBe(false);
    });

    it('updates the cached last index when new messages are appended', () => {
      chatState.loadMessages([
        { role: 'user', blocks: [{ type: 'text', content: 'q' }], timestamp: 1 },
        { role: 'assistant', blocks: [{ type: 'text', content: 'A1' }], timestamp: 2 },
      ]);
      expect(component.isLastAssistant(1)).toBe(true);

      chatState.loadMessages([
        { role: 'user', blocks: [{ type: 'text', content: 'q' }], timestamp: 1 },
        { role: 'assistant', blocks: [{ type: 'text', content: 'A1' }], timestamp: 2 },
        { role: 'user', blocks: [{ type: 'text', content: 'q2' }], timestamp: 3 },
        { role: 'assistant', blocks: [{ type: 'text', content: 'A2' }], timestamp: 4 },
      ]);
      expect(component.isLastAssistant(1)).toBe(false);
      expect(component.isLastAssistant(3)).toBe(true);
    });
  });

  describe('model selector wiring', () => {
    it('forwards the composer modelSelected event straight to ChatStateService.applyModelSelection', () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      fixture.detectChanges();
      const applySpy = vi
        .spyOn(fixture.componentInstance.chat, 'applyModelSelection')
        .mockResolvedValue(undefined);
      const composer = fixture.debugElement.query(By.directive(ComposerComponent));

      composer.triggerEventHandler('modelSelected', {
        catalogId: 'claude-sonnet-5',
        wireId: 'claude-sonnet-5',
        providerId: 'anthropic',
        kind: 'anthropic_oauth',
      });

      expect(applySpy).toHaveBeenCalledWith({
        catalogId: 'claude-sonnet-5',
        wireId: 'claude-sonnet-5',
        providerId: 'anthropic',
        kind: 'anthropic_oauth',
      });
    });
  });

  describe('deferred effort notice after a pick the live session did not take', () => {
    async function deferEffort(level: string): Promise<void> {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd, args) => {
        if (cmd === 'apply_chat_effort') throw new Error('no active session');
        return base(cmd, args);
      };
      chatState.handleStreamChunk({
        chunk_type: 'SystemInit',
        data: { model: 'claude-fable-5', session_id: 'sess-held' },
      });
      chatState.handleStreamChunk({ chunk_type: 'Text', data: { content: 'Hello' } });
      chatState.handleStreamChunk({
        chunk_type: 'Result',
        data: { session_id: 'sess-held' },
      } as never);
      await chatState.applyEffortSelection(level);
      fixture.detectChanges();
    }

    const notice = () =>
      fixture.debugElement.query(By.css('[data-testid="effort-deferred-notice"]'));
    const restart = () =>
      fixture.debugElement.query(By.css('[data-testid="effort-deferred-restart"]'));

    it('stays hidden while no pick is deferred', () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      fixture.detectChanges();
      expect(notice()).toBeNull();
    });

    it('names the saved level, says the session did not confirm it and warns that restarting stops background tasks', async () => {
      await deferEffort('max');

      const text = ((notice().nativeElement as HTMLElement).textContent ?? '').replace(/\s+/g, ' ');
      expect(text).toContain('Effort Max is saved for new sessions');
      expect(text).toContain('this session did not confirm it');
      expect(text).not.toContain('keeps its current effort');
      expect(text).toContain("stops this session's background tasks");
    });

    it('Restart now asks the chat state to restart for the deferred effort', async () => {
      await deferEffort('low');
      const restartSpy = vi.spyOn(chatState, 'restartForDeferredEffort').mockResolvedValue();

      (restart().nativeElement as HTMLButtonElement).click();

      expect(restartSpy).toHaveBeenCalledTimes(1);
    });

    it('disables Restart now while a turn streams', async () => {
      await deferEffort('low');
      void chatState.sendMessage('next question');
      fixture.detectChanges();

      expect((restart().nativeElement as HTMLButtonElement).disabled).toBe(true);
    });
  });

  describe('per-tab composer draft and scroll restore', () => {
    function scrollEl(): HTMLDivElement {
      return fixture.nativeElement.querySelector(
        '[data-testid="chat-message-list"]'
      ) as HTMLDivElement;
    }

    it('saves the outgoing tab draft/scroll on switch and restores the incoming tab values', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const composer = composerOf(fixture);
      composer.setText('draft on tab one');
      const el = scrollEl();
      Object.defineProperty(el, 'scrollHeight', { value: 1000, configurable: true });
      el.scrollTop = 250;
      el.dispatchEvent(new Event('scroll'));

      const tab1 = chatState.activeTabId();
      await chatState.openTabInCurrentProject();
      fixture.detectChanges();
      await fixture.whenStable();

      const store1 = chatState.tabs().get(tab1)!;
      expect(store1.composerDraft()).toBe('draft on tab one');
      expect(store1.scrollPosition).toBe(250);
      expect(composer.text.value).toBe('');
      expect(el.scrollTop).toBe(1000);

      chatState.activateTab(tab1);
      fixture.detectChanges();
      await fixture.whenStable();

      expect(composer.text.value).toBe('draft on tab one');
      expect(el.scrollTop).toBe(250);
    });

    it('persists the draft and plan mode across the component being destroyed and recreated (nav-rail switch)', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const composer = composerOf(fixture);
      composer.setText('half-written thought');
      composer.togglePlanMode();
      fixture.detectChanges();

      const tabId = chatState.activeTabId();
      fixture.destroy();
      expect(chatState.tabs().get(tabId)!.composerDraft()).toBe('half-written thought');
      expect(chatState.tabs().get(tabId)!.composerPlanMode()).toBe(true);

      const fixture2 = TestBed.createComponent(ChatComponent);
      const component2 = fixture2.componentInstance;
      await component2.ngOnInit();
      fixture2.detectChanges();
      await fixture2.whenStable();

      const composer2 = fixture2.debugElement.query(By.directive(ComposerComponent))
        .componentInstance as ComposerComponent;
      expect(composer2.text.value).toBe('half-written thought');
      expect(composer2.planMode()).toBe(true);

      fixture2.destroy();
    });

    it('applies a tab switch synchronously, with no window where a fast send could reach the wrong tab', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const composer = composerOf(fixture);
      composer.setText('alpha');

      const tab1 = chatState.activeTabId();
      await chatState.openTabInCurrentProject();
      fixture.detectChanges();
      await fixture.whenStable();
      composer.setText('beta');
      fixture.detectChanges();
      await fixture.whenStable();

      chatState.activateTab(tab1);
      fixture.detectChanges();
      expect(composer.text.value).toBe('alpha');
    });

    it('ngOnDestroy does not clobber the stored draft when the composer is not rendered', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const composer = composerOf(fixture);
      composer.setText('saved before auth hiccup');
      fixture.detectChanges();

      const tabId = chatState.activeTabId();
      const store = chatState.tabs().get(tabId)!;
      fixture.destroy();
      expect(store.composerDraft()).toBe('saved before auth hiccup');

      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'no_provider');
      const fixture2 = TestBed.createComponent(ChatComponent);
      const component2 = fixture2.componentInstance;
      await component2.ngOnInit();
      fixture2.detectChanges();
      fixture2.destroy();

      expect(store.composerDraft()).toBe('saved before auth hiccup');
    });

    it("keeps each tab's draft independent across a destroy/recreate round trip", async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const tab1 = chatState.activeTabId();
      composerOf(fixture).setText('draft on tab one');

      const tab2 = await chatState.openTabInCurrentProject();
      fixture.detectChanges();
      await fixture.whenStable();
      composerOf(fixture).setText('draft on tab two');
      fixture.detectChanges();

      fixture.destroy();

      const fixture2 = TestBed.createComponent(ChatComponent);
      const component2 = fixture2.componentInstance;
      await component2.ngOnInit();
      fixture2.detectChanges();
      await fixture2.whenStable();
      const composer2 = () =>
        fixture2.debugElement.query(By.directive(ComposerComponent))
          .componentInstance as ComposerComponent;

      expect(chatState.activeTabId()).toBe(tab2);
      expect(composer2().text.value).toBe('draft on tab two');

      chatState.activateTab(tab1);
      fixture2.detectChanges();
      await fixture2.whenStable();
      expect(composer2().text.value).toBe('draft on tab one');

      fixture2.destroy();
    });

    it('does not snap a restored mid-scroll tab to the bottom when new content streams into it', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const el = scrollEl();
      Object.defineProperty(el, 'scrollHeight', { value: 1000, configurable: true });
      Object.defineProperty(el, 'clientHeight', { value: 400, configurable: true });
      el.scrollTop = 250;
      el.dispatchEvent(new Event('scroll'));

      const tab1 = chatState.activeTabId();
      await chatState.openTabInCurrentProject();
      fixture.detectChanges();
      await fixture.whenStable();

      chatState.activateTab(tab1);
      fixture.detectChanges();
      await fixture.whenStable();
      expect(el.scrollTop).toBe(250);

      chatState.handleStreamChunk({ chunk_type: 'Text', data: { content: 'new content' } });
      fixture.detectChanges();
      await fixture.whenStable();

      expect(el.scrollTop).toBe(250);
    });

    it('brings a tab that followed its stream back at the live end after it grew in the background', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const el = scrollEl();
      Object.defineProperty(el, 'scrollHeight', { value: 1000, configurable: true });
      Object.defineProperty(el, 'clientHeight', { value: 400, configurable: true });
      el.scrollTop = 600;
      el.dispatchEvent(new Event('scroll'));

      const tab1 = chatState.activeTabId();
      await chatState.openTabInCurrentProject();
      fixture.detectChanges();
      await fixture.whenStable();
      expect(chatState.tabs().get(tab1)!.scrollPosition).toBeNull();

      chatState
        .tabs()
        .get(tab1)!
        .handleStreamChunk({
          chunk_type: 'Text',
          data: { content: 'streamed while another tab was open' },
        });
      Object.defineProperty(el, 'scrollHeight', { value: 1600, configurable: true });

      chatState.activateTab(tab1);
      fixture.detectChanges();
      await fixture.whenStable();
      expect(el.scrollTop).toBe(1600);

      chatState.handleStreamChunk({ chunk_type: 'Text', data: { content: ' and more' } });
      fixture.detectChanges();
      await fixture.whenStable();
      chatState.handleStreamChunk({ chunk_type: 'Text', data: { content: ' and the rest' } });
      Object.defineProperty(el, 'scrollHeight', { value: 2400, configurable: true });
      fixture.detectChanges();
      await fixture.whenStable();

      expect(el.scrollTop).toBe(2400);
    });

    it('pins the list when the user sends after scrolling up, and keeps it when the reply commits', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      fixture.detectChanges();

      const el = scrollEl();
      Object.defineProperty(el, 'scrollHeight', { value: 1000, configurable: true });
      Object.defineProperty(el, 'clientHeight', { value: 400, configurable: true });
      el.scrollTop = 100;
      el.dispatchEvent(new Event('scroll'));

      await component.sendMessage({ payload: 'next question', displayText: 'next question' });
      fixture.detectChanges();
      await fixture.whenStable();
      expect(el.scrollTop).toBe(1000);

      el.scrollTop = 100;
      el.dispatchEvent(new Event('scroll'));
      chatState.handleStreamChunk({ chunk_type: 'Text', data: { content: 'the answer' } });
      chatState.handleStreamChunk({ chunk_type: 'Result', data: { session_id: 'sid' } });
      fixture.detectChanges();
      await fixture.whenStable();

      expect(chatState.messages.at(-1)?.role).toBe('assistant');
      expect(el.scrollTop).toBe(100);
    });

    it('leaves the composer untouched on a no-op re-activation of the already-active tab', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const composer = composerOf(fixture);
      composer.setText('typing');
      const tab1 = chatState.activeTabId();

      chatState.activateTab(tab1);
      fixture.detectChanges();
      await Promise.resolve();

      expect(composer.text.value).toBe('typing');
    });

    it('an attachment staged in one tab is not visible in another, and survives the round trip', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const composer = composerOf(fixture);
      const tab1 = chatState.activeTabId();
      const store1 = chatState.tabs().get(tab1)!;
      await store1.composerAttachments.add(
        new File(['x'], 'a.png', { type: 'image/png' }),
        'image',
        async () => makeStagedImage('a.png', { previewUrl: 'blob:a' })
      );
      fixture.detectChanges();
      expect(composer.attachmentDraft().records()).toHaveLength(1);

      await chatState.openTabInCurrentProject();
      fixture.detectChanges();
      await fixture.whenStable();

      expect(composer.attachmentDraft().records()).toHaveLength(0);
      expect(store1.composerAttachments.records()).toHaveLength(1);

      chatState.activateTab(tab1);
      fixture.detectChanges();
      await fixture.whenStable();

      expect(composer.attachmentDraft().records()).toHaveLength(1);
      expect(composer.attachmentDraft().records()[0].previewUrl).toBe('blob:a');
    });

    it('closing a tab with a staged attachment revokes its preview URL', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const tab1 = chatState.activeTabId();
      const store1 = chatState.tabs().get(tab1)!;
      await store1.composerAttachments.add(
        new File(['x'], 'a.png', { type: 'image/png' }),
        'image',
        async () => makeStagedImage('a.png', { previewUrl: 'blob:to-revoke' })
      );

      await chatState.openTabInCurrentProject();
      fixture.detectChanges();
      await fixture.whenStable();

      const revokeSpy = vi.spyOn(URL, 'revokeObjectURL');
      await chatState.requestCloseTab(tab1);

      expect(revokeSpy).toHaveBeenCalledWith('blob:to-revoke');
      revokeSpy.mockRestore();
    });
  });

  describe('session-ended banner', () => {
    const banner = () => fixture.debugElement.query(By.css('[data-testid="session-ended-banner"]'));
    const resumeBtn = () =>
      fixture.debugElement.query(By.css('[data-testid="session-ended-resume"]'));
    const newBtn = () => fixture.debugElement.query(By.css('[data-testid="session-ended-new"]'));

    it('stays hidden for the default single tab', () => {
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      fixture.detectChanges();
      expect(banner()).toBeNull();
    });

    it('shows a Resume button for a known session and reconnects it on click', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const tab1 = chatState.activeTabId();
      const tab2 = await chatState.openTabInCurrentProject();
      const store2 = chatState.tabs().get(tab2)!;
      store2.seedSessionId('ended-session');
      chatState.activateTab(tab1);
      store2.markSessionEnded();
      chatState.activateTab(tab2);
      fixture.detectChanges();

      expect(banner()).toBeTruthy();
      const bannerText = (banner().nativeElement as HTMLElement).textContent ?? '';
      expect(bannerText.replace(/\s+/g, ' ')).toContain(
        'Session ended by a restart. Your next message resumes this conversation and resends its history (more tokens).'
      );
      expect(resumeBtn()).toBeTruthy();
      expect(newBtn()).toBeTruthy();

      const invokeCalls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        invokeCalls.push(cmd);
        if (cmd === 'get_conversation') return { session_id: 'ended-session', messages: [] };
        return undefined;
      };

      (resumeBtn().nativeElement as HTMLButtonElement).click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(invokeCalls).toContain('resume_conversation');
      expect(store2.sessionEnded()).toBe(false);
      expect(banner()).toBeNull();
    });

    it('shows "Start new conversation" instead of Resume when no session id is known', async () => {
      setProject('test');
      projectState['setStatus'](projectState.defaultProject() ?? 'test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();

      const tab1 = chatState.activeTabId();
      const tab2 = await chatState.openTabInCurrentProject();
      const store2 = chatState.tabs().get(tab2)!;
      chatState.activateTab(tab1);
      store2.markSessionEnded();
      chatState.activateTab(tab2);
      fixture.detectChanges();

      expect(banner()).toBeTruthy();
      expect(resumeBtn()).toBeNull();
      expect(newBtn()).toBeTruthy();

      const resetSpy = vi.spyOn(chatState, 'resetForNewConversation');
      (newBtn().nativeElement as HTMLButtonElement).click();
      await fixture.whenStable();

      expect(resetSpy).toHaveBeenCalled();
    });
  });

  describe('changing the harness or the configuration of a tab', () => {
    const anthropic = {
      id: 'anthropic',
      kind: 'anthropic_oauth',
      group: 'subscription',
      name: 'Anthropic subscription',
      base_url: null,
      model: null,
      context_tokens: null,
      has_api_key: false,
      has_custom_headers: false,
      status: 'signed_in',
      works_with: [{ slug: 'claude-code', name: 'Claude Code' }],
      can_sign_in: true,
    };
    const choices = [
      {
        slug: 'claude-code',
        name: 'Claude Code',
        experimental: false,
        models: [
          {
            model: 'opus',
            configuration_id: 'anthropic',
            configuration_name: 'Anthropic subscription',
            unavailable: null,
          },
          {
            model: 'qwen',
            configuration_id: 'local',
            configuration_name: 'Local server',
            unavailable: null,
          },
        ],
        unavailable: null,
      },
      {
        slug: 'codex',
        name: 'Codex',
        experimental: true,
        models: [
          {
            model: 'gpt-5',
            configuration_id: 'chatgpt',
            configuration_name: 'ChatGPT',
            unavailable: null,
          },
        ],
        unavailable: null,
      },
    ];
    let listed: unknown[];
    let pair: Record<string, unknown>;
    let calls: Array<{ cmd: string; args?: Record<string, unknown> }>;
    let left: LeftPair | null;
    let startFails: string | null;
    let signIn: SignIn;
    let containersRun: boolean;

    async function ready(): Promise<void> {
      setProject('test');
      projectState['setStatus']('test', 'ready');
      await component.ngOnInit();
      fixture.detectChanges();
      await fixture.whenStable();
      await chatState.refreshChatPair();
      fixture.detectChanges();
      await fixture.whenStable();
      fixture.detectChanges();
    }

    function startedOn(): unknown {
      return calls.filter((c) => c.cmd === 'start_chat').at(-1)?.args?.['selection'];
    }

    function overlayText(): string {
      return document.querySelector('[data-testid="pair-change-overlay"]')?.textContent ?? '';
    }

    function overlayButton(testid: string): HTMLElement {
      return document.querySelector(`[data-testid="${testid}"]`) as HTMLElement;
    }

    function withConversation(): void {
      chatState._setState({
        messages: [{ role: 'user', blocks: [{ type: 'text', content: 'earlier' }], timestamp: 1 }],
        currentBlocks: [],
      });
    }

    beforeEach(() => {
      listed = choices;
      pair = {
        harness: 'claude-code',
        model: 'opus',
        configuration_id: 'anthropic',
        context_tokens: null,
        state: 'running',
        session_id: null,
        configuration: anthropic,
      };
      calls = [];
      left = null;
      startFails = null;
      signIn = 'signed_out';
      containersRun = true;
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        calls.push({ cmd, args });
        switch (cmd) {
          case 'list_llm_pairs':
            return listed;
          case 'get_chat_pair':
            return pair;
          case 'start_chat': {
            if (startFails !== null) throw startFails;
            const asked = args?.['selection'] as object | undefined;
            return { ...pair, ...(left ? {} : asked), left };
          }
          case 'get_sign_in':
            return signIn;
          case 'check_containers_running':
            return containersRun;
          default:
            return base(cmd, args);
        }
      };
    });

    it('asks before starting a new chat when the harness changes in a tab with messages', async () => {
      await ready();
      withConversation();

      composerOf(fixture).harnessSelected.emit('codex');
      await fixture.whenStable();

      fixture.detectChanges();

      expect(overlayText()).toContain('Start a new chat with Codex?');
      expect(overlayText()).toContain(
        'This chat runs on Claude Code. A chat keeps its harness, so Codex starts a new chat in this tab. This conversation stays in the history.'
      );
      expect(overlayButton('pair-change-confirm').textContent?.trim()).toBe('New chat with Codex');
      expect(startedOn()).toBeUndefined();
      expect(chatState.messages).toHaveLength(1);
    });

    it('names the configuration the chat runs on when another configuration is picked', async () => {
      await ready();
      withConversation();

      composerOf(fixture).pairSelected.emit(choices[0].models[1]);
      fixture.detectChanges();

      expect(overlayText()).toContain(
        'This chat runs on Anthropic subscription. A chat keeps its configuration, so Local server starts a new chat in this tab.'
      );
      expect(overlayButton('pair-change-confirm').textContent?.trim()).toBe(
        'New chat with Local server'
      );
    });

    it('starts the new chat on the chosen pair after the confirmation', async () => {
      await ready();
      withConversation();
      composerOf(fixture).harnessSelected.emit('codex');
      fixture.detectChanges();

      overlayButton('pair-change-confirm').click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(overlayText()).toBe('');
      expect(startedOn()).toEqual({
        harness: 'codex',
        model: 'gpt-5',
        configuration_id: 'chatgpt',
      });
      expect(chatState.messages).toEqual([]);
    });

    it('keeps the conversation when the confirmation is cancelled', async () => {
      await ready();
      withConversation();
      composerOf(fixture).harnessSelected.emit('codex');
      fixture.detectChanges();

      overlayButton('pair-change-cancel').click();
      fixture.detectChanges();

      expect(overlayText()).toBe('');
      expect(startedOn()).toBeUndefined();
      expect(chatState.messages).toHaveLength(1);
    });

    it('switches an empty tab to the chosen harness without a question', async () => {
      await ready();

      composerOf(fixture).harnessSelected.emit('codex');
      await fixture.whenStable();
      fixture.detectChanges();

      expect(overlayText()).toBe('');
      expect(startedOn()).toEqual({
        harness: 'codex',
        model: 'gpt-5',
        configuration_id: 'chatgpt',
      });
    });

    it('starts the tab on another configuration of the same harness and leaves the project default and the stack alone', async () => {
      await ready();
      const local = { harness: 'claude-code', model: 'qwen', configuration_id: 'local' };

      composerOf(fixture).pairSelected.emit(choices[0].models[1]);
      await fixture.whenStable();

      const started = calls.filter((c) => c.cmd === 'start_chat').at(-1);
      expect(started?.args).toMatchObject({ project: 'test', selection: local });
      expect(calls.map((c) => c.cmd)).not.toContain('set_default_llm_pair');
      expect(calls.map((c) => c.cmd)).not.toContain('apply_pending_changes');
    });

    it('shows a refused pick only in the tab that made it', async () => {
      await ready();
      const reason = "the configuration 'local' sends custom headers and bypasses the LLM proxy";
      const first = chatState.activeTabId();
      const second = await chatState.openTabInCurrentProject();
      chatState.activateTab(first);
      fixture.detectChanges();
      left = { kind: 'kept_earlier', reason };

      composerOf(fixture).pairSelected.emit(choices[0].models[1]);
      await fixture.whenStable();
      fixture.detectChanges();
      expect(composerOf(fixture).modelError()).toContain(reason);

      chatState.activateTab(second);
      fixture.detectChanges();
      await fixture.whenStable();
      fixture.detectChanges();
      expect(composerOf(fixture).modelError()).toBe('');

      chatState.activateTab(first);
      fixture.detectChanges();
      expect(composerOf(fixture).modelError()).toContain(reason);
    });

    it('confirms in the tab that asked, also after another tab was opened from outside', async () => {
      await ready();
      const asking = chatState.activeTabId();
      const other = await chatState.openTabInCurrentProject();
      withConversation();
      chatState.activateTab(asking);
      withConversation();
      composerOf(fixture).pairSelected.emit(choices[0].models[1]);
      fixture.detectChanges();
      expect(overlayText()).toContain('Local server');
      calls.length = 0;

      chatState.activateTab(other);
      fixture.detectChanges();
      expect(overlayText()).toBe('');

      chatState.activateTab(asking);
      fixture.detectChanges();
      overlayButton('pair-change-confirm').click();
      await fixture.whenStable();

      expect(calls.filter((c) => c.cmd === 'start_chat').map((c) => c.args?.['tabId'])).toEqual([
        asking,
      ]);
      expect(chatState.tabs().get(other)?.hasConversation()).toBe(true);
    });

    it('offers the models of the other Claude Code configurations while the experimental harnesses flag is off', async () => {
      await ready();

      expect(composerOf(fixture).otherChoices()).toEqual([
        {
          model: 'qwen',
          configuration_id: 'local',
          configuration_name: 'Local server',
          unavailable: null,
        },
      ]);
    });

    it('starts another harness on its first available model', async () => {
      const [claude, codex] = choices;
      const blocked = { ...codex.models[0], unavailable: { reason: 'refused', by_policy: true } };
      listed = [claude, { ...codex, models: [blocked, { ...codex.models[0], model: 'gpt-6' }] }];
      await ready();

      composerOf(fixture).harnessSelected.emit('codex');
      await fixture.whenStable();

      expect(startedOn()).toEqual({
        harness: 'codex',
        model: 'gpt-6',
        configuration_id: 'chatgpt',
      });
    });

    it('reads the models again when the pair of the tab is read again', async () => {
      await ready();
      const refused = { reason: 'not the default', by_policy: false };
      const [claude] = choices;
      listed = [
        { ...claude, models: [claude.models[0], { ...claude.models[1], unavailable: refused }] },
      ];
      pair = { ...pair };

      await chatState.refreshChatPair();

      await vi.waitFor(() => {
        fixture.detectChanges();
        expect(composerOf(fixture).otherChoices()[0].unavailable).toEqual(refused);
      });
      expect(composerOf(fixture).ownChoices()[0].unavailable).toBeNull();
    });

    it('shows the plan limits of the subscription the tab runs on, and none elsewhere', async () => {
      const limits = vi.spyOn(TestBed.inject(PlanUsageService), 'limits');
      await ready();
      expect(component.planLimits()).toBeNull();
      expect(limits).toHaveBeenLastCalledWith('test', 'anthropic', expect.any(Number));
      limits.mockClear();

      pair = {
        ...pair,
        configuration_id: 'local',
        configuration: { ...anthropic, id: 'local', kind: 'local' },
      };
      await chatState.refreshChatPair();

      expect(component.planLimits()).toBeNull();
      expect(limits).not.toHaveBeenCalled();
    });

    describe('while a tab waits for a sign-in', () => {
      function element(testid: string): HTMLElement | null {
        return document.querySelector(`[data-testid="${testid}"]`);
      }

      async function signedOutTab(): Promise<void> {
        await ready();
        withConversation();
        chatState.handleStreamChunk({
          chunk_type: 'Error',
          data: { content: 'Not logged in', turn_ended: true, kind: 'authentication_failed' },
        });
        await vi.waitFor(() => expect(chatState.activeStore().signInNeeded()).not.toBeNull());
        fixture.detectChanges();
      }

      it('asks for it, keeps the messages and takes no input in that tab', async () => {
        await signedOutTab();

        expect(element('sign-in-overlay')?.textContent).toContain(
          'Signed out of Anthropic subscription'
        );
        expect(element('sign-in-overlay')?.textContent).toContain('Your messages are kept.');
        expect(chatState.messages).toHaveLength(2);
        expect(element('chat-view')).toBeTruthy();
        expect(fixture.nativeElement.querySelector('app-composer textarea').disabled).toBe(true);
      });

      it('leaves another tab alone', async () => {
        await signedOutTab();

        await chatState.openTabInCurrentProject();
        fixture.detectChanges();

        expect(element('sign-in-overlay')).toBeNull();
        expect(element('tab-signed-out')).toBeNull();
        expect(fixture.nativeElement.querySelector('app-composer textarea').disabled).toBe(false);
      });

      it('opens the sign-in of that configuration', async () => {
        const navigate = vi.spyOn(TestBed.inject(Router), 'navigate').mockResolvedValue(true);
        await signedOutTab();

        element('sign-in-confirm')?.click();

        expect(navigate).toHaveBeenCalledWith(['/projects', 'test', 'llm'], {
          queryParams: { signIn: 'anthropic' },
        });
      });

      it('keeps a way to it once the question was put off', async () => {
        const navigate = vi.spyOn(TestBed.inject(Router), 'navigate').mockResolvedValue(true);
        await signedOutTab();
        expect(element('tab-signed-out')).toBeNull();

        element('sign-in-dismiss')?.click();
        fixture.detectChanges();

        expect(element('sign-in-overlay')).toBeNull();
        expect(element('tab-signed-out')?.textContent).toContain('Anthropic subscription');
        element('tab-sign-in')?.click();
        expect(navigate).toHaveBeenCalled();
      });

      it('words the question of a chat that never started', async () => {
        startFails = 'Claude is not authenticated. Please authenticate first.';
        await ready();
        await vi.waitFor(() => expect(chatState.activeStore().signInNeeded()).not.toBeNull());
        fixture.detectChanges();

        expect(element('sign-in-overlay')?.textContent).toContain(
          'Sign in to Anthropic subscription'
        );
      });
    });

    it('shows a start that waits for an apply in its tab, with a way to try again', async () => {
      startFails = "the containers cannot serve 'anthropic' until its changes are applied";
      await ready();
      const banner = (): HTMLElement | null =>
        document.querySelector('[data-testid="tab-start-error"]');
      await vi.waitFor(() => {
        fixture.detectChanges();
        expect(banner()?.textContent).toContain('until its changes are applied');
      });
      expect(document.querySelector('[data-testid="chat-view"]')).toBeTruthy();

      startFails = null;
      overlayButton('tab-start-retry').click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(banner()).toBeNull();
    });

    it('keeps a conversation on screen when the last configuration of the project is removed', async () => {
      await ready();
      withConversation();

      projectState['setStatus']('test', 'no_provider');
      fixture.detectChanges();
      expect(document.querySelector('[data-testid="chat-view"]')).toBeTruthy();

      chatState.resetForNewConversation();
      fixture.detectChanges();
      expect(document.querySelector('[data-testid="chat-view-no-provider"]')).toBeTruthy();
    });

    it('asks for a restart in the tab it is for only', async () => {
      await ready();
      withConversation();
      await component.newConversation();
      fixture.detectChanges();
      const asked = (): Element | null =>
        document.querySelector('[data-testid="restart-confirm-overlay"]');
      expect(asked()).toBeTruthy();

      await chatState.openTabInCurrentProject();
      fixture.detectChanges();

      expect(asked()).toBeNull();
    });
  });

  function setProject(name: string | null): void {
    projectState.defaultProject.set(name);
    projectState.bootProject.set(name);
    TestBed.tick();
  }
});
