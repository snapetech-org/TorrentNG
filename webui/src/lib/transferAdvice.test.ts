import { describe, expect, it } from 'vitest'
import { advice, configuredCap, explainEvent } from './transferAdvice'
const item = {complete:false, peers_connected:0, down_rate:0}
const report = {state:'downloading', is_private:false, tracker_errors:1, tracker_warnings:0,
  bytes_left:100, active_jobs:0, reasons:[], next_actions:[]}
describe('Transfer advice', () => {
  it('puts confirmed disk and lifecycle evidence before speculative swarm issues', () => {
    const root = {ok:false, readonly:false, available_bytes:0}
    expect(advice({item, report, root})).toMatch(/Reconnect/)
    expect(advice({item:{...item,finalizing:true}, report, root})).toMatch(/disk confirmation/)
    expect(advice({item, report:{...report,state:'paused'}})).toMatch(/paused/)
    expect(advice({item, report:{...report,state:'queued'}})).toMatch(/slot/)
    expect(advice({item,report,root:{...root,ok:true}})).toMatch(/free space/)
    expect(advice({item})).toMatch(/not confirmed/)
  })
  it('uses the lower enabled cap and accounts for live traffic', () => {
    const global = {speed_limits_mode:true,download_limit:100}
    const local = {download_limit:200}
    expect(configuredCap({local,global})).toEqual({bytes:100,shared:true})
    expect(configuredCap({local,global:{...global,speed_limits_mode:false}})).toEqual({bytes:200,shared:false})
    expect(advice({item:{...item,down_rate:95},report,global})).toMatch(/near/)
    expect(advice({item,report,global})).toMatch(/tracker/)
    expect(advice({item,report:{...report,is_private:true},trackers:0})).toMatch(/private/)
    expect(advice({item:{...item,down_rate:10},report,global})).toMatch(/arriving/)
  })
  it('labels missing transition evidence without attributing it to the last action', () => {
    const event = {id:7,timestamp:1,kind:'torrent_state_changed'}
    expect(explainEvent({...event,payload:{to:'seeding'}})).toMatch(/No cause/)
    expect(explainEvent({...event,payload:{to:'seeding',amount_left:0}})).toMatch(/finished/)
    expect(explainEvent({...event,payload:{to:'paused'}})).toMatch(/who/)
  })
})
