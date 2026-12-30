import { appendFileSync, existsSync, readFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { createInterface } from 'node:readline';

const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
let streaming = false;
let stopped = false;
let timestamp = 0;
let printing;
let pending, expired;
let compaction;
let replies = 0;
let model = 'initial';
let effort = 'low';
let title;
let sessionId = 'native-session';
let sessionFile;
let login, browser, extensionAbort, signedIn = false;
let compactAbort, stateAfterAbort = 0;
const waitFor = async marker => { while (!existsSync(marker)) await delay(5); };
const mcp = existsSync('simulate-oauth');
const extension = process.argv.find(arg => arg.endsWith('pie-permission.mjs'));
const tag = extension && readFileSync(extension, 'utf8').match(/const title = "([^"]+)"/)[1];

const out = frame => process.stdout.write(JSON.stringify(frame) + '\n');
const statusNotice = (suffix, statusText) => out({ type:'extension_ui_request', id:'notice', method:'setStatus', statusKey:tag + suffix, statusText });
if (tag) statusNotice('-ready', sessionId);
if (existsSync('damage-startup')) {
  process.stdout.write('bad startup record\n');
  statusNotice('-ready', sessionId);
  out({type:'response', command:'get_state', id:'stale', success:true, data:{}});
}
if (existsSync('simulate-passive-notices')) {
  for (let i = 0; i < 80; i++) out({type:'extension_cache_updated', version:3, count:i});
  out({type:'extension_loaded', title:'Fixture', message:'Extension loaded'});
  out({type:'extension_ui_request', method:'showBanner', id:'startup-banner', text:'Startup banner'});
  out({type:'extension_ui_request', method:'select', id:'startup-question', title:'STARTUP DIALOG', options:['a','b']});
}
if (existsSync('simulate-callback-failure')) {
  statusNotice('-bridge', sessionId);
  void (async () => {
    while (!existsSync('start-callback')) await delay(5);
    const callback = {task_id:'b'.repeat(32), receipt:'c'.repeat(32), session:sessionId};
    statusNotice('-callback', JSON.stringify(callback));
    out({type:'compaction_start', reason:'threshold'});
    statusNotice('-callback-failed', JSON.stringify({...callback, receipt:'d'.repeat(32)}));
    out({type:'compaction_end', reason:'threshold', aborted:true});
    while (!existsSync('fail-callback')) await delay(5);
    statusNotice('-callback-failed', JSON.stringify(callback));
  })();
}
const response = (command, data, success = true) => out({ type: 'response', id: command.id, command: command.type, success, data });
const notify = message => out({ type:'extension_ui_request', id: 'notice', method:'notify', message });
const oauthUrl = 'http://127.0.0.1:1/no-browser-is-launched';
const oauthRedirect = 'http://127.0.0.1:1/callback?code=synthetic';
const oauthReply = existsSync('simulate-oauth-reply');
const mcpControl = (id, kind, snapshot) => out({ type:'extension_ui_request', id:'mcp-control', method:'setStatus', statusKey:'pie-mcp-v1', statusText:JSON.stringify({protocol:1, sessionId, id, kind, success:true, snapshot}) });
const status = (nonce, value) => out({ type: 'extension_ui_request', id: 'notice', method: 'setStatus', statusKey: '__pie_shared_steer_v4', statusText: nonce + ' ' + value });
const custom = (type, nonce, text, withdrawn = false) => out({ type, message: { role: 'custom', customType: 'pie-shared-steer', content: text, details: { id: nonce, withdrawn } } });
const end = (aborted = false) => {
  streaming = false;
  pending = undefined;
  out({ type: 'agent_end' });
  out({ type: 'agent_settled', aborted });
};

for await (const line of input) {
  const command = JSON.parse(line);
  appendFileSync('writes.jsonl', JSON.stringify(command) + '\n');
  switch (command.type) {
    case 'get_state': {
      const snapshot = { sessionId, sessionFile, sessionName: title, isStreaming: streaming, isCompacting: !!compaction, pendingMessageCount: 0, model: {provider:'fixture', id:model}, thinkingLevel:effort };
      if (stateAfterAbort && ++stateAfterAbort === 3) {
        void (async () => {
          await waitFor('release-stop-fence');
          if (existsSync('bad-stop-fence')) delete snapshot.pendingMessageCount;
          response(command, snapshot);
        })();
      } else response(command, snapshot);
      break;
    }
    case 'get_messages': response(command, {messages:[]}); break;
    case 'get_session_stats':
      response(command, {
        sessionId: printing.message === 'stats-foreign' ? 'old-session' : sessionId,
        cost: printing.message === 'stats-invalid' ? -1 : 0.125,
      });
      break;
    case 'get_commands': response(command, {commands: [
      ...tag ? [{name:'__pie_shared_steer_v4', source:'extension'}] : [],
      {name:'fixture_title', source:'extension'},
      {name:'__pie_btw_v1', source:'extension'},
      ...mcp ? ['mcp', '__pie_mcp_get_v1', '__pie_mcp_save_v1', '__pie_mcp_open_v1', '__pie_reload_v1'].map(name => ({name, source:'extension'})) : [],
    ]}); break;
    case 'get_available_models': response(command, {models:['initial', 'updated', 'raced'].map(id => ({provider:'fixture', id}))}); break;
    case 'set_model': {
      const racing = existsSync('race-compaction');
      if (racing && compactAbort && !stateAfterAbort) process.exit(1);
      model = command.modelId;
      if (racing && model === 'raced' && compaction) {
        effort = 'low';
        const applied = model;
        void (async () => {
          await waitFor('release-raced-model');
          response(command, {provider:command.provider, id:applied});
        })();
      } else response(command, {provider:command.provider, id:model});
      break;
    }
    case 'set_thinking_level':
      if (command.level === 'max') response(command, undefined, false);
      else { effort = command.level; response(command, {level:effort}); }
      break;
    case 'switch_session':
      sessionFile = command.sessionPath;
      sessionId = JSON.parse(readFileSync(sessionFile, 'utf8').split('\n')[0]).id;
      response(command, {cancelled:false});
      break;
    case 'prompt': {
      if (mcp && command.message.startsWith('/__pie_mcp_get_v1 ')) {
        const {id} = JSON.parse(command.message.slice('/__pie_mcp_get_v1 '.length));
        mcpControl(id, 'get', {revision:'fixture', trusted:false, errors:[], exposures:[], servers:[{name:'mock', enabled:true, exposure:'direct', source:'user', writable:true, transport:'HTTP', description:'', overrides:0, toolCount:0, tools:[]}]});
        response(command, {disposition:'handled'});
        break;
      }
      if (mcp && command.message === '/mcp login mock') {
        login = command;
        notify('Sign in to MCP server "different" in your browser:\nhttp://127.0.0.1:1/foreign');
        notify('Sign in to MCP server "mock" in your browser:\n' + oauthUrl);
        notify('Sign in to MCP server "mock" in your browser:\nhttp://127.0.0.1:1/late-url');
        const prompt = () => out({type:'extension_ui_request', method:'input', id:'oauth-redirect', title:'Waiting for sign-in to "mock". If the browser cannot reach this machine, paste the URL it was redirected to.'});
        if (existsSync('hold-oauth-prompt')) void waitFor('release-oauth-prompt').then(prompt);
        else prompt();
        break;
      }
      if (mcp && command.message.startsWith('/__pie_mcp_open_v1 ')) {
        const {id, url, sessionId: target} = JSON.parse(command.message.slice('/__pie_mcp_open_v1 '.length));
        if (url !== oauthUrl || target !== sessionId || !login || browser) process.exit(1);
        browser = {command, id};
        break;
      }
      if (mcp && command.message === '/mcp') {
        notify(`mock: ${signedIn ? 'connected' : 'disconnected'} (direct)`);
        response(command, {disposition:'handled'});
        break;
      }
      if (command.message.startsWith('/__pie_btw_v1 ')) {
        const {id} = JSON.parse(command.message.slice('/__pie_btw_v1 '.length));
        response(command, {disposition:'handled'});
        out({type:'extension_ui_request', method:'setStatus', id:'foreign', statusKey:'pie-btw-v1',
          statusText:JSON.stringify({id, sessionId:'elsewhere', ok:true, text:'FOREIGN'})});
        out({type:'extension_ui_request', method:'setStatus', id:'text', statusKey:'pie-btw-v1',
          statusText:JSON.stringify({id, sessionId, ok:true, text:'tool-free fixture answer'})});
        break;
      }
      if (command.message.startsWith('/__pie_shared_steer_v4 ')) {
        const {id, text, cancel, check, skip} = JSON.parse(command.message.split(' ').slice(1).join(' '));
        if (check || skip) {
          if (id !== pending?.id || text !== undefined) process.exit(2);
          if (skip) {
            expired = { ...pending, skip: command };
            pending = undefined;
          } else if (pending.text === 'recover') {
            status(id, 'consumed');
            response(command, {disposition:'handled'});
          } else {
            pending.check = command;
          }
          break;
        }
        if (expired) {
          for (const old of [expired.command, expired.check, expired.skip]) response(old, {disposition:'handled'});
          status(expired.id, 'sending');
          custom('message_end', expired.id, expired.text);
          expired = undefined;
        }
        if (text === 'end-before-reply') {
          end();
          pending = {id, text, command};
          break;
        }
        if (text === 'recover' || text === 'no-reply') {
          pending = {id, text, command};
          break;
        }
        if (!cancel) {
          pending = { id, text, command };
          if (text === 'withdraw-me' || text === 'defer') break;
          status(id, 'sending');
          custom('message_start', id, text);
          if (text === 'consume') {
            custom('message_end', 'foreign-nonce', text);
            custom('message_end', id, text);
            response(command, {disposition:'handled'});
            custom('message_end', id, text);
            end();
          } else {
            response(command, {disposition:'handled'});
          }
        } else if (pending?.text === 'withdraw-me') {
          status(id, 'sending');
          status(id, 'withdrawn');
          response(command, {disposition:'handled'});
          response(pending.command, {disposition:'handled'});
          custom('message_end', id, [], true);
        } else if (pending?.text === 'lost-withdrawal') {
          process.exit(0);
        } else if (pending?.text === 'defer') {
          status(id, 'deferred');
          response(pending.command, {disposition:'handled'});
          status(id, 'too_late');
          response(command, {disposition:'handled'});
        } else {
          custom('message_end', id, pending.text);
          status(id, 'too_late');
          response(command, {disposition:'handled'});
        }
        break;
      }
      if (command.message.startsWith('/fixture_title')) {
        if (command.message.endsWith(' fail')) {
          out({type:'extension_error', event:'command', extensionPath:'command:fixture_title', error:'synthetic command failure'});
        } else {
          title = 'title from extension';
          for (const type of ['message_start', 'message_update', 'message_end']) {
            out({type, message:{role:'futureNotice',content:'Command message'}});
          }
          out({type:'extension_command_update', text:'Command extension notice'});
        }
        response(command, {disposition:'handled'});
        break;
      }
      stopped = false;
      streaming = true;
      printing = command;
      out({type:'agent_start'});
      if (command.message === 'stop-before-echo') {
        response(command, {disposition:'started'});
        break;
      }
      const message = {role:'user', content:[{type:'text', text:command.message}], timestamp: ++timestamp};
      out({type:'message_end', message});
      response(command, {disposition:'started'});
      if (command.message.startsWith('stats-')) end();
      if (command.message === 'large-edit') {
        for (const size of [365257, 3 * 1024 * 1024]) {
          const tool = {toolName:'edit', toolCallId:`edit-${size}`};
          out({type:'tool_execution_start', ...tool, args:{path:'index.html', edits:[{oldText:'a', newText:'b'}]}});
          const patch = `--- index.html\n+++ index.html\n@@ -1,2 +1,2 @@\n ${'x'.repeat(size)}\n-a\n+b\n`;
          out({type:'tool_execution_end', ...tool, isError:false, result:{content:[{type:'text', text:'Saved'}], details:{patch}}});
        }
        end();
      }
      if (command.message === 'stop-with-extension') {
        out({type:'extension_ui_request', method:'select', id:'stop-question', title:'Which option?', options:['a','b']});
      }
      if (command.message === 'passive-notices') {
        out({type:'extension_ui_request', method:'select', id:'notice-question', title:'Which option?', options:['a','b']});
        // Notifications can carry an id, even one equal to a pending decision's.
        out({type:'extension_ui_request', method:'showBanner', id:'notice-question', content:[{type:'text', text:'Mid-turn banner'}]});
        out({type:'extension_ui_request', method:'cacheReady', id:'notice-question', count:128});
        out({type:'message_end', message:{role:'futureNotice',display:false,content:'Hidden notice'}});
        out({type:'extension_ui_request', method:'setStatus', id:'notice-question', statusKey:'other', statusText:'PRIVATE STATUS', message:'PRIVATE STATUS'});
        for (const widgetLines of [['Widget text'], ['Widget text'], [], ['Widget text']]) {
          out({type:'extension_ui_request', method:'setWidget', id:'notice-question', widgetKey:'index', widgetLines});
        }
        out({type:'message_end', message:{role:'custom', customType:'fixture-event', display:true, content:'Finished indexing'}});
        out({type:'extension_ui_request', method:'futureDialog', id:'future-question', expectsReply:true, title:'UNSUPPORTED DIALOG'});
        out({type:'extension_ui_request', method:'confirm', id:'second-dialog', title:'Concurrent confirmation', message:'Must not approve'});
      }
      if (command.message === 'notice-invalid-json') process.stdout.write('{PRIVATE_PAYLOAD}\n[]\n');
      if (command.message === 'notice-eof') process.exit(0);
      if (command.message === 'notice-bad-response') {
        response({...command, id:'uncorrelated'});
        statusNotice('-ready', sessionId);
        out({type:'agent_settled', sessionId:'foreign'});
        out({type:'message_end', sessionId:'foreign', message:{role:'assistant', content:[{type:'text', text:'PRIVATE_PAYLOAD'}]}});
      }
      if (command.message === 'notice-duplicate-dialog') {
        out({type:'extension_ui_request', method:'select', id:'duplicate', title:'Choose', options:['a','b']});
        out({type:'extension_ui_request', method:'futureDialog', id:'duplicate', expectsReply:true, title:'Unsafe to answer'});
      }
      if (command.message.startsWith('notice-')) {
        out({type:'extension_marker', summary:`Still running: ${process.pid}`});
        await waitFor('allow-end');
        end();
      }
      if (command.message === 'permission') {
        out({type:'extension_ui_request', method:'confirm', id:'review-1', title:tag,
          message:JSON.stringify({id:'tool/1', tool:'not_in_inventory', input:{cwd:'/elsewhere', operation:'custom'}, nonce:'11111111-2222-4333-a444-555555555555'})});
      }
      break;
    }
    case 'extension_ui_response':
      if (command.id === 'startup-question' || command.id === 'future-question') {
        if (command.cancelled !== true || command.confirmed !== undefined || command.value !== undefined) process.exit(1);
        break;
      }
      if (command.id === 'second-dialog') {
        if (command.confirmed !== false || command.value !== undefined) process.exit(1);
        break;
      }
      if (command.id === 'notice-question') {
        if (command.value !== 'b') process.exit(1);
        end();
        out({type:'message_end', message:{role:'futureNotice',content:'After settlement'}});
        out({type:'extension_idle', summary:'Idle notice'});
        break;
      }
      if (command.id === 'oauth-redirect') {
        if (oauthReply) {
          if (!login || browser || command.value !== oauthRedirect || command.cancelled !== undefined) process.exit(1);
          const action = login;
          login = undefined;
          void (async () => {
            await waitFor('finish-oauth-reply');
            signedIn = true;
            notify('Signed in to MCP server "mock" (0 tools).');
            response(action, {disposition:'handled'});
          })();
          break;
        }
        if (!login || !browser || command.cancelled !== true || command.value !== undefined) process.exit(1);
        notify('Sign-in cancelled.');
        response(login, {disposition:'handled'});
        mcpControl(browser.id, 'open');
        response(browser.command, {disposition:'handled'});
        login = browser = undefined;
        break;
      }
      if (command.id === 'stop-question') {
        if (!extensionAbort || !command.cancelled) process.exit(1);
        end(true);
        response(extensionAbort);
        extensionAbort = undefined;
        break;
      }
      if (command.id !== 'review-1' || ++replies !== 1 || typeof command.confirmed !== 'boolean') process.exit(1);
      out({type:'extension_ui_request', method:'setStatus', id:'receipt', statusKey:tag+'-result',
        statusText:JSON.stringify({id:'tool/1', nonce:'11111111-2222-4333-a444-555555555555', allowed:command.confirmed})});
      end();
      break;
    case 'compact':
      if (compaction || model !== 'updated') process.exit(1);
      compaction = command;
      if (existsSync('hold-compaction-start')) {
        void (async () => {
          while (!existsSync('release-compaction-start')) await delay(5);
          if (compaction !== command) process.exit(1);
          out({type:'compaction_start', reason:'manual'});
        })();
      } else out({type:'compaction_start', reason:'manual'});
      if (existsSync('finish-compaction-naturally')) {
        void (async () => {
          await waitFor('finish-compaction');
          if (compaction !== command) process.exit(1);
          const result = {summary:'Fixture summary', firstKeptEntryId:'kept', tokensBefore:100};
          compaction = undefined;
          out({type:'compaction_end', reason:'manual', aborted:false, result});
          response(command, result);
        })();
      }
      break;
    case 'abort':
      if (compaction) {
        out({type:'compaction_end', reason:'manual', aborted:true});
        response(compaction, undefined, false);
        compaction = undefined;
        if (existsSync('race-compaction')) {
          compactAbort = command;
          void (async () => {
            await waitFor('release-compaction-abort');
            stateAfterAbort = 1;
            response(command);
          })();
        } else response(command);
        break;
      }
      if (!printing || stopped) process.exit(1);
      stopped = true;
      if (printing.message === 'stop-with-extension') {
        extensionAbort = command;
        break;
      }
      end(true);
      response(command);
      break;
    case 'clear_queue': response(command, {}); break;
    default: process.exit(1);
  }
}
