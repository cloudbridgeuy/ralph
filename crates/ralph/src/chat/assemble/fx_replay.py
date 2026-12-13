#!/usr/bin/python3
import json, os, sys
root = os.getcwd()
with open(root + '/argv', 'a') as f: f.write(json.dumps(sys.argv[1:]) + '\n')
def send(x): print(json.dumps(x), flush=True)
pending = None
mode = None
notices = False
def update(value):
    send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'replay','update':value}})
def ask(name, ident):
    send({'jsonrpc':'2.0','id':ident,'method':'session/request_permission','params':{'sessionId':'replay','toolCall':{'toolCallId':str(ident),'name':name,'title':name,'kind':'other','status':'pending','rawInput':{'code':'return 2+2','allowWrites':True}},'options':[{'optionId':'allow_once','name':'Allow once','kind':'allow_once'},{'optionId':'reject_once','name':'Reject','kind':'reject_once'}]}})
for line in sys.stdin:
    msg = json.loads(line)
    with open(root + '/wire', 'a') as f: f.write(json.dumps(msg) + '\n')
    method = msg.get('method')
    if method == 'initialize':
        notices = isinstance(msg.get('params', {}).get('clientCapabilities', {}).get('session', {}).get('notices'), dict)
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'systemPrompt': {}}}}
    elif method == 'session/new':
        size = len('\n\n'.join(block['text'] for block in msg['params']['systemPrompt']).encode('utf-8'))
        if size > 65536:
            send({'jsonrpc':'2.0','id':msg['id'],'error':{'code':-32602,'message':f'systemPrompt exceeds the 64 KiB limit: {size} bytes'}})
            continue
        result = {'sessionId': 'replay', 'configOptions':[{'id':'model','currentValue':'actual-replay-model'}]}
    elif method == 'session/prompt':
        text = msg['params']['prompt'][0]['text']
        if text.endswith('EXIT'): os._exit(0)
        if not notices: update({'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'[context] FX-CONTEXT-MARKER\n'}})
        update({'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'REPLAY-'}})
        if notices: update({'sessionUpdate':'notice','severity':'info','title':'FX-CONTEXT-MARKER'})
        update({'sessionUpdate':'future_replay_tag','title':'FX-UNKNOWN-MARKER'})
        update({'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'ANSWER'}})
        if 'CANCEL-GRACEFUL' in text or 'CANCEL-HUNG' in text:
            pending = msg['id']
            mode = 'hung' if 'CANCEL-HUNG' in text else 'graceful'
            ask('mcp_mcptools_execute', 90)
            continue
        if text.endswith('first'):
            pending = msg['id']
            ask('mcp_ralph-chat_probe_echo', 91)
            continue
        result = {'stopReason':'end_turn','usage':{'inputTokens':7042,'outputTokens':52,'cacheReadTokens':4913,'reasoningTokens':33}}
    elif method == 'session/cancel':
        if mode == 'graceful':
            send({'jsonrpc':'2.0','id':pending,'result':{'stopReason':'cancelled'}})
        continue
    elif msg.get('id') == 91:
        send({'jsonrpc':'2.0','id':pending,'result':{'stopReason':'end_turn','usage':{'inputTokens':7042,'outputTokens':52,'cacheReadTokens':4913,'reasoningTokens':33}}})
        continue
    else:
        continue
    send({'jsonrpc':'2.0','id':msg['id'],'result':result})
    if method == 'session/new' and notices: update({'sessionUpdate':'notice','severity':'warning','title':'FX-STARTUP-MARKER'})
