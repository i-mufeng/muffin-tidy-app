import assert from "node:assert/strict";
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const browser = await chromium.launch({headless:true});
const page = await browser.newPage({ viewport:{ width:1080, height:760 } });
const errors = [], external = [];
page.setDefaultTimeout(10000);
page.on("pageerror", e => errors.push(e.message));
page.on("request", req => {
  const url = new URL(req.url());
  if (["http:", "https:"].includes(url.protocol) && !["127.0.0.1", "localhost", "mtidy-review.localhost"].includes(url.hostname)) {
    external.push(url.hostname);
  }
});
try {
  await page.goto(process.env.TIDY_URL || "http://127.0.0.1:1420", {timeout:45000});
  const jpeg = await page.evaluate(() => document.createElement("canvas").toDataURL("image/jpeg").split(",")[1]);
  await page.route("http://mtidy-review.localhost/**", route => route.fulfill({
    contentType: "image/jpeg", headers: { "Cache-Control":"no-store" }, body:Buffer.from(jpeg,"base64"),
  }));
  await page.evaluate(async () => {
    const { mockIPC, mockConvertFileSrc } = await import("/node_modules/@tauri-apps/api/mocks.js");
    mockConvertFileSrc("windows");
    window.calls = [];
    window.fail = [];
    const assets = Array.from({length:40},(_,i)=>({
      asset_id:"item"+i, asset_rev:2, decision_rev:3, state:"complete", decision:"pending", favorite:false,
      capture_time:"", evidence:"", rating:0, members:[{name:"shot"+i+".jpg", bytes:99, file_id:"file"+i, role:"photo", ordinal:0}],
    }));
    for (const [i, clip] of ["mov","mp4","mov",null].entries()) {
      const still = assets[i].members[0];
      still.role = clip ? "still" : "embedded";
      if (i === 2) still.name = "shot2.HEIC";
      if (i === 1) {
        still.file_id = "file0";
        still.name = "shot0.jpg"; // same cover and file name, different motion file
      }
      if (clip) assets[i].members.push({name:"video"+i+"."+clip,bytes:133,file_id:"motion"+i,role:"motion",ordinal:0});
    }
    const groups = Array.from({length:10},(_,i)=>{
      const members = assets.slice(i*4,i*4+4).map(asset=>({ asset, score:82, reason:"规则", selection:"候选" }));
      return {group_id:"g"+i, snapshot_id:"snapshot"+i, manual:false, pinned_id:null,
        representative:members[0].asset.asset_id, members, candidates:members.map(m=>m.asset.asset_id), unscored:0, review_hint:true};
    });
    const seq = 7;
    let nonce=0,plan,test;
    const pilot = {pair:false,four:false,reverse:false,valid:0,flips:0,requests:0,images:0,input_tokens:0,output_tokens:0,estimated_micro:0,unknown:0};
    const state = window.reviewState = {seq,can_send:false,configured:false,enabled:false,model:"deepseek-flash",revision:"init",
      batch_micro:0,day_micro:0,day_calls:0,used_micro:0,reserved_micro:0,unknown_micro:0,remaining_micro:0,
      used_calls:0,reserved_calls:0,remaining_calls:0, jobs:[],unknown:[],pilot};
    const status = () => structuredClone(state);
    mockIPC(async(cmd,args)=>{
      if (cmd!=="catalog_call") throw new Error(cmd);
      const r=args.request;
      if (r.action !== "preview") window.calls.push(structuredClone(r));
      if (r.action==="pick") return {token:"t"+(++nonce),path:"/picked/"+nonce};
      if (r.action==="open") return {session:"own",library_id:"library",epoch:"epoch",root:"/root",media:"/media",change_seq:seq};
      if (r.session !== "own") throw new Error("篡改会话");
      const now = Math.floor(Date.now()/1000);
      switch (r.action) {
        case "focus": case "view": return null;
        case "stats": return {files:40,assets:40,unassembled:0,change_seq:seq};
        case "page": return {seq,items:assets,total:40,offset:0,review:0,selected:0,focus_id:"item0"};
        case "preview": return "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>";
        case "suggestions": return {seq,total:10,analyzed:40,unavailable:0,groups,backend:"cpu",paused:false};
        case "vision_selection": {
          const ids=r.selected.map(m=>m.asset_id);
          return groups.map(g=>({...g,members:g.members.filter(m=>ids.includes(m.asset.asset_id)),
            candidates:g.candidates.filter(id=>ids.includes(id))})).filter(g=>g.members.length);
        }
        case "vision_status": return {installed:true,cuda:true,cuda_available:true,revision:"p9",ort:"test"};
        case "vision_analyze": return {seq,computed:40,hits:0,retries:0,groups:groups.map(group=>({
          backend:"cuda",group:{...group,candidates:[...group.candidates].reverse()},note:"离线",
        }))};
        case "review_status": return status();
        case "review_reset":
        case "review_end":
        case "review_cancel": {
          for(const row of state.jobs) {
            if (r.plan_id && row.plan_id!==r.plan_id || r.request_id && row.request_id!==r.request_id) continue;
            if (row.state==="reserved") row.state="cancelled";
          }
          return status();
        }
        case "review_exclude": state.excluded=r.exclude;return status();
        case "review_configure":
          if (r.update==="connect") {
            state.configured=true;
            state.revision=crypto.randomUUID();
            state.enabled=false;
          }
          if (r.update==="limits") {
            state.batch_micro=r.batch_micro;
            state.day_micro=state.remaining_micro=r.day_micro;
            state.day_calls=state.remaining_calls=r.day_calls;
          }
          if (r.update==="disable") state.enabled=false;
          if (r.update==="enable") state.enabled=true;
          if (r.update==="disconnect") {
            state.configured=state.enabled=false;
            state.cleanup_pending=true;
          }
          if (r.update==="cleanup") state.cleanup_pending=false;
          if (r.update==="clear") {
            state.jobs=[];
            if (window.lostClear) throw new Error("模拟清理回执丢失");
          }
          return status();
        case "review_preview": {
          if (r.seq!==seq || r.groups.length>8 || !r.operation_id || r.query.filter!=="all") throw new Error("范围不符");
          test=r.pilot;
          if (!test && state.excluded) throw new Error("含已排除成员");
          const planned = (test ? [{mode:"send",selected:assets.slice(0,test==="pair"?2:4)}] : r.groups).map(g=>{
            const mode=g.mode;
            const attached=g.frames||[];
            if (window.badCodec && attached.length) throw new Error("无法解码动态照片");
            const choices=window.missingFrame ? attached.slice(1) : attached;
            const selected=choices.length?[...g.selected].reverse():g.selected;
            const estimate=n=>Math.ceil(((n*1024+2048)*2+768*8)*6/5);
            const frame_micro=mode==="send"?estimate(selected.length+choices.length)-estimate(selected.length):0;
            return {mode, request_id:crypto.randomUUID(),refresh:!!g.refresh,reserve_micro:mode==="send"?estimate(selected.length)+frame_micro:0,
              scope:choices.length?"with_frames":"cover_only", frame_micro,
              cached_at:mode==="cache_only"?now:undefined,pictures:selected.map((m,i)=>({
                asset_id:test?null:m.asset_id,selection_no:test?null:g.selected.indexOf(m)+1,
                name:test?"合成"+i:assets.find(a=>a.asset_id===m.asset_id).members[0].name,label:"ABCD"[i],
                width:300,height:150,bytes:963,local_rank:i+1,
                url:window.invalidPic ? "https://untrusted.invalid/pixel":"http://mtidy-review.localhost/"+crypto.randomUUID(),
                frames:choices.filter(f=>f.asset_id===m.asset_id).map(f=>({
                  slot:f.slot,pts_100ns:f.slot===1?4420000:14570000,width:300,height:150,bytes:963,
                  url:window.invalidFrame?"https://untrusted.invalid/frame":"http://mtidy-review.localhost/"+crypto.randomUUID(),
                })),
              }))};
          });
          const calls=planned.filter(g=>g.mode==="send").length;
          plan={ plan_id:crypto.randomUUID(), digest:crypto.randomUUID(), expires_at:now+(window.expiring?2:599),
            model:state.model,groups:planned,calls,reserve_micro:planned.reduce((n,g)=>n+g.reserve_micro,0) };
          const current=structuredClone(plan);
          if (window.inconsistentTotal) current.reserve_micro = 0;
          if (window.duplicateRequest) current.groups[1].request_id = current.groups[0].request_id;
          if(window.delayPreview) await new Promise(resolve=>{window.finishPreview=resolve;});
          return current;
        }
        case "review_confirm": {
          if(!plan || r.plan_id!==plan.plan_id || r.digest!==plan.digest || plan.expires_at<=now) throw new Error("陈旧预演");
          state.jobs=plan.groups.map((g,i)=>({
            plan_id:r.plan_id,number:i+1,request_id:g.request_id,expires_at:now+600,version:1,
            state:g.mode==="send"?"reserved":g.mode==="cache_only"?"cached":"local",amount_micro:g.reserve_micro,
            scope:g.scope,labels:g.pictures.map(({label,name,selection_no,local_rank,frames})=>({label,name,selection_no,local_rank,
              frames:frames.map(({slot,pts_100ns})=>({slot,pts_100ns}))})),
          }));
          if(window.waitAuth) await new Promise(resolve=>{window.finishAuth=resolve;});
          return status();
        }
        case "review_advance": {
          const job=state.jobs.find(j=>j.plan_id===r.plan_id && j.request_id===r.request_id && j.version===r.version);
          if (!job || job.state!=="reserved") throw new Error("重复发送");
          job.state="sending";
          job.version++;
          if (test) {
            pilot[test]=true;
            pilot.valid++;pilot.requests++;
            pilot.images+=job.labels.length;
            pilot.input_tokens+=400;pilot.output_tokens+=60;
            pilot.estimated_micro+=5000;
          }
          if(window.cross) {
            await new Promise(resolve=>{window.settleOther=resolve;});
            job.state="ranked";
            job.note="第一组已结算";
            const old=status();
            old.jobs[1].state="reserved";
            return old;
          }
          if(window.hold) {
            const late=status();
            late.jobs[0].state="ranked";late.jobs[0].note="迟到结果不可显示";
            await new Promise(resolve=>{window.finishSend=resolve;});
            return late;
          }
          if(window.unknown) {
            state.unknown=[{attempt_id:"receipt",version:3,amount_micro:25000,plan_id:r.plan_id,number:job.number,budget_day:"2026-12-20"}];
            state.unknown_micro=25000;job.state="unknown";
          } else if (window.abstain) {
            job.state="abstained";job.result={reason:"too_similar"};
            job.fusion={ local:"B", cloud:null, fused:null, reason:"abstain", disagreement:false, scores:[], order:[] };
          } else {
            job.state="ranked";
            job.result={order:job.labels.map(l=>l.label).reverse(),evidence:job.labels.map(l=>({
              id:l.label,view:l.frames.length?"f"+l.frames[0].slot:"cover",tags:["framing","clear_subject"],
            }))};
          }
          return status();
        }
        case "review_verify_pilot":
          state.can_send=pilot.verified=true;
          pilot.billed_micro=r.amount_micro;
          return status();
        case "review_reconcile":
          if(r.attempt_id!=="receipt" || r.version!==3 || r.amount_micro!==3000 || r.reason!=="billed")
            throw new Error("核账记录不一致");
          state.unknown=[];state.unknown_micro=0;
          state.jobs[0].charge_state="settled";state.jobs[0].amount_micro=r.amount_micro;
          return status();
        default: window.fail.push(r.action);throw new Error(r.action);
      }
    },{shouldMockEvents:true});
  });
  const btn = name => page.getByRole("button",{name,exact:true});
  const click = name => btn(name).click();
  const calls = action => page.evaluate(action=>window.calls.filter(r=>r.action===action),action);
  const set = flags => page.evaluate(flags=>Object.assign(window,flags),flags);
  const idle = () => page.locator('.catalog[aria-busy="false"]').waitFor();
  const double = async label => {
    await btn(label).waitFor();
    await btn(label).evaluate(el=>{el.click();el.click();});
  };
  const consent = page.getByLabel(/已核对本次发送/);
  const draft = page.getByRole("region",{name:"确认复评"});
  const confirm = async n => {
    const label="确认授权 "+n+" 张并预留费用";
    assert.ok(await btn(label).isDisabled());
    await consent.check();
    await double(label);
    await btn("发送第 1 组").waitFor();
  };
  const prepare = () => click("准备 DeepSeek 复评");
  const back = async () => {await click("返回相似与评分");await idle();};
  await page.locator(".library").click({timeout:45000});
  for (const name of ["选择图库目录","选择原片目录","打开图库","复评设置"]) {
    await click(name);
    await idle();
  }
  await btn("预演 · 两张合成图").waitFor();
  assert.equal((await calls("suggestions")).length,0);
  assert.equal((await calls("review_reset")).length,1);
  await click("预演 · 两张合成图");
  await draft.getByText(/请返回核对凭据/).waitFor();
  assert.ok(await consent.isDisabled());
  await click("放大第 1 组 A");await click("关闭大图");
  await click("撤销预演");
  await click("连接 DeepSeek");
  await page.locator('label:has-text("每批上限") input').fill("1.000001");
  await click("保存限额");await click("开启复评");
  const actions=await calls("review_configure");
  assert.equal(actions[1].batch_micro,1000001);
  assert.equal((await calls("review_advance")).length,0);
  for (const [i, [name,n]] of [["两张合成图",2],["四张合成图",4],["交换四张顺序",4]].entries()) {
    await click("预演 · "+name);
    await confirm(n);
    assert.equal((await calls("review_advance")).length,i);
    await double("发送第 1 组");
    await btn("已通过 · "+name).waitFor();
    assert.equal((await calls("review_advance")).length,i+1);
    assert.deepEqual((await calls("review_preview")).at(-1).groups,[]);
  }
  await page.getByLabel("试点实际总扣款（元）").fill("0.014");
  await click("确认试点账单");
  await page.getByText(/实际 ¥0.014/).waitFor();
  assert.equal((await calls("review_verify_pilot"))[0].amount_micro,14000);
  assert.equal(await page.getByText(/与本地首选不同/).count(),0);
  assert.equal((await calls("suggestions")).length,0);
  await click("相似与评分");await idle();
  await prepare();
  await page.getByText(/与本地首选不同/).first().waitFor();
  // The native decision is scoped to one complete, fresh, static label set.
  await page.evaluate(() => {
    const ranked=(labels,order,fused,scores,reason="shadow",scope="cover_only",state="ranked")=>({
      plan_id:"advice",request_id:crypto.randomUUID(),number:1,state,scope,amount_micro:0,
      labels:[...labels].map(label=>({label,name:label+".jpg"})),
      result:{order:[...order]},
      fusion:{local:"A",cloud:order[0],fused:fused[0]||null,order:[...fused],scores,reason,disagreement:true},
    });
    window.reviewState.jobs=[
      ranked("AB","BA","",[],"pair"),
      ranked("ABC","BCA","BAC",[.675,.65,.175]),
      ranked("ABCD","BDCA","BACD",[.783,.65,.333,.233],"shadow","cover_only","cached"),
      ranked("ABC","BAC","",[],"unscored"),
      ranked("ABC","BAC","AAD",[.9,.8,.7]),
      ranked("ABC","BAC","ABC",[.8,.65,.05],"shadow","with_frames"),
      ranked("ABC","BAC","ABC",[.8,.65,.05],"shadow","cover_only","stale"),
    ];
  });
  await click("刷新记录");
  await page.getByText(/两项只并列比较/).waitFor();
  await page.getByText(/模拟融合 · B › A › C ·/).waitFor();
  await page.getByText(/B 0.783 · A 0.650/).waitFor();
  await page.getByText(/本地评分不完整/).waitFor();
  await page.getByText(/动态附帧结果独立展示/).waitFor();
  assert.equal(await page.getByText(/模拟融合/).count(),2);
  assert.equal((await calls("review_advance")).length,3);
  await click("下一批");
  await page.getByLabel("第 10 组加入本批").uncheck();
  await click("本批留在本机");
  await click("预演本批 1 组");await draft.waitFor();
  assert.equal((await calls("review_preview")).at(-1).groups[0].snapshot_id,"snapshot8");
  await click("撤销预演");
  await page.getByLabel("第 10 组加入本批").check();
  await click("本批仅用缓存");await click("预演本批 2 组");
  await draft.getByText(/缓存于/).first().waitFor();
  await click("确认仅在本机处理");
  await page.getByText("已用缓存").first().waitFor();
  const cache=(await calls("review_preview")).at(-1);
  assert.deepEqual(cache.groups.map(g=>g.snapshot_id),["snapshot8","snapshot9"]);
  assert.ok(cache.groups.every(g=>g.mode==="cache_only"));
  assert.equal((await calls("review_advance")).length,3);
  await click("上一批");
  await page.getByLabel("第 2 组处理方式").selectOption("local_only");
  await page.getByLabel("强制刷新").first().check();
  const priorConfirmations = (await calls("review_confirm")).length;
  for (const issue of ["inconsistentTotal", "duplicateRequest"]) {
    await set({ [issue]: true });
    const before = (await calls("review_end")).length;
    await click("预演本批 8 组");
    await page.waitForFunction(n => window.calls.filter(r => r.action === "review_end").length > n ||
      document.querySelector('[aria-label="确认复评"]'), before);
    assert.equal(await draft.count(), 0, issue);
    assert.equal((await calls("review_end")).length, before + 1);
    assert.equal((await calls("review_confirm")).length, priorConfirmations);
    await set({ [issue]: false });
  }
  await click("预演本批 8 组");
  await draft.getByText(/可能重复计费/).waitFor();
  assert.equal(await draft.locator("figure").count(),32);
  await confirm(28);
  assert.equal(await btn("发送第 2 组").count(),0);
  await set({ hold:true });
  await double("发送第 1 组");
  await page.waitForFunction(()=>window.finishSend);
  await click("撤销第 1 组");
  await click("撤销整批");
  await page.evaluate(()=>window.finishSend());
  await btn("预演本批 8 组").waitFor();
  const revokes=await calls("review_cancel");
  assert.ok(revokes[0].request_id && !revokes[1].request_id);
  assert.equal(await page.getByText("迟到结果不可显示").count(),0);
  await click("刷新记录");
  assert.equal((await calls("review_advance")).length,4);
  await set({hold:false});
  await back();
  const marks=page.locator("#catalog-analysis .member input");
  for(let i=0;i<5;i++) await marks.nth(i).check();
  await prepare();
  await click("禁止勾选项外发");
  await click("预演本批 2 组");
  await page.getByText("含已排除成员",{exact:true}).waitFor();
  await click("解除外发排除…");await click("确认解除");
  const exclude=await calls("review_exclude");
  assert.deepEqual(exclude.map(e=>e.exclude),[true,false]);
  assert.equal(exclude[0].selected.length,5);
  await click("预演本批 2 组");await draft.waitFor();
  const manual=(await calls("review_preview")).at(-1);
  assert.deepEqual(manual.groups.map(g=>g.selected.length),[3,2]);
  assert.deepEqual(manual.groups.flatMap(g=>g.selected.map(a=>a.asset_id)),["item0","item1","item2","item3","item4"]);
  assert.ok(manual.groups.every(g=>!g.frames.length));
  await click("撤销预演");
  await click("按原组取候选");
  await set({invalidPic:true});
  await click("预演本批 1 组");
  await draft.getByText(/成品加载失败/).waitFor();
  assert.ok(await consent.isDisabled());
  await click("撤销预演");
  await set({invalidPic:false,expiring:true});
  await click("预演本批 1 组");await draft.waitFor();
  await page.getByText("授权已过期，请重新预演。").waitFor();
  assert.equal(await draft.count(),0);
  await set({expiring:false,unknown:true});
  await click("预演本批 1 组");await confirm(4);await click("发送第 1 组");
  const chargePlan=(await calls("review_confirm")).at(-1).plan_id;
  await page.getByText("2026-12-20 · 批次 "+chargePlan.slice(0,8)+" · 第 1 组").waitFor();
  await page.getByLabel("实际扣款（元）",{exact:true}).fill("0.003");
  await click("确认已核账");await btn("确认已核账").waitFor({state:"detached"});
  await page.getByText("未得到结果，费用已核对").waitFor();
  assert.equal((await calls("review_advance")).length,5);
  await set({unknown:false,abstain:true});
  await click("预演本批 1 组");await confirm(4);await click("发送第 1 组");
  await page.getByText(/差别太小/).waitFor();
  await page.getByRole("region",{name:"复评任务"}).getByText(/B · 组内原第 2 项 · .*（本地首选）/).waitFor();
  assert.equal(await page.getByText(/模拟融合/).count(),0);
  await back();
  await click("清空勾选");await click("勾选本页可见照片");
  await prepare();
  await page.getByText("10 组 · 40 项").waitFor();
  await click("下一批");await click("预演本批 2 组");await draft.waitFor();
  assert.deepEqual((await calls("review_preview")).at(-1).groups[0].selected.map(a=>a.asset_id),
    ["item32","item33","item34","item35"]);
  await back();
  await click("清空勾选");await click("本地 AI 初筛");
  await click("初筛当前页");await click("用初筛结果准备复评");
  await click("预演本批 8 组");await confirm(32);
  const semantic=(await calls("review_preview")).at(-1);
  assert.deepEqual(semantic.groups[0].selected.map(x=>x.asset_id),["item3","item2","item1","item0"]);
  await back();
  await prepare();
  await btn("预演本批 8 组").waitFor();
  assert.equal(await btn("发送第 1 组").count(),0);
  await click("下一批");
  await click("预演本批 2 组");
  await consent.check();
  await set({waitAuth:true});
  await click("确认授权 8 张并预留费用");
  await page.waitForFunction(()=>window.finishAuth);
  await click("撤销预演");
  await page.evaluate(()=>window.finishAuth());
  await set({waitAuth:false});
  await btn("预演本批 2 组").waitFor();
  assert.equal(await btn("发送第 1 组").count(),0);
  await click("上一批");
  // B is withdrawn while A's call is active. A's late projection still
  // shows B as reserved, so only a fresh read may unlock C.
  await click("预演本批 8 组");await confirm(32);
  await set({cross:true});
  await click("发送第 1 组");await page.waitForFunction(()=>window.settleOther);
  await click("撤销第 2 组");
  await btn("撤销第 2 组").waitFor({state:"detached"});
  assert.ok(await btn("发送第 3 组").isDisabled());
  await page.evaluate(()=>window.settleOther());
  await page.getByText("第一组已结算").waitFor();
  assert.equal(await btn("发送第 2 组").count(),0);
  await set({cross:false});
  await click("发送第 3 组");
  await page.getByText(/差别太小/).first().waitFor();
  await click("撤销整批");
  await back();
  await set({abstain:false});
  for (let i=0;i<4;i++) await marks.nth(i).check();
  await prepare();
  const pickFrame=(n,slot)=>page.getByRole("checkbox",{name:new RegExp("第 1 组第 "+n+" 项 .* 附帧 "+slot+"$")});
  const localPreview=()=>click("预演本批 1 组");
  assert.equal(await page.getByRole("checkbox",{name:/附帧 [12]$/}).count(),8);
  await page.getByText("本批已选 0 帧").waitFor();
  // Four assets, eight extra frames. Choose in reverse order and verify
  // chronological delivery even after native label randomization.
  for (let n=1;n<=4;n++) for (const slot of [2,1]) await pickFrame(n,slot).check();
  await localPreview();await draft.waitFor();
  const choices=(await calls("review_preview")).at(-1).groups[0].frames;
  assert.deepEqual(choices,[0,1,2,3].flatMap(i=>[1,2].map(slot=>({asset_id:"item"+i,slot}))));
  assert.equal(await draft.locator("figure").count(),12);
  for (const [label,position] of [["C",2],["D",1]]) {
    const caption = "组内原第 " + position + " 项 · shot0.jpg";
    for(const view of [""," 附帧 1"," 附帧 2"]) {
      const zoom = btn("放大第 1 组 " + label + view);
      await draft.locator("figure").filter({has:zoom}).getByText(caption,{exact:false}).waitFor();
    }
  }
  await draft.getByText("其中附帧额外预留 ¥0.019661").waitFor();
  await click("放大第 1 组 D 附帧 2");
  await page.getByRole("dialog").getByText(/1\.457 秒 · 组内原第 1 项 · shot0\.jpg/).waitFor();
  await click("关闭大图");
  await consent.check();
  const confirmCount=(await calls("review_confirm")).length;
  const endCount=(await calls("review_end")).length;
  await click("撤回第 1 组 D 附帧 1");
  await page.getByText("本批已选 7 帧").waitFor();
  assert.equal((await calls("review_end")).length,endCount+1);
  assert.equal((await calls("review_confirm")).length,confirmCount);
  assert.ok(!(await pickFrame(1,1).isChecked()));
  assert.ok(await pickFrame(1,2).isChecked());
  await localPreview();await draft.waitFor();
  assert.ok(!(await consent.isChecked()));
  assert.ok(await btn("确认授权 11 张并预留费用").isDisabled());
  await click("撤销预演");
  await click("本批改为仅封面");
  await pickFrame(1,2).check();
  await set({badCodec:true});
  await localPreview();
  await page.getByText("无法解码动态照片",{exact:true}).waitFor();
  assert.equal(await draft.count(),0);
  assert.ok(await pickFrame(1,2).isChecked());
  await set({badCodec:false,missingFrame:true});
  await localPreview();
  await page.getByText(/预演与勾选的封面、附帧或费用不一致/).waitFor();
  assert.equal(await draft.count(),0);
  await set({missingFrame:false,invalidFrame:true});
  await localPreview();
  await draft.getByText(/成品加载失败/).waitFor();
  assert.ok(await consent.isDisabled());
  await click("撤销预演");
  await set({invalidFrame:false});
  await click("本批仅用缓存");
  await localPreview();
  await draft.getByText("其中附帧额外预留 ¥0.00").waitFor();
  await click("确认仅在本机处理");
  assert.equal((await calls("review_advance")).length,8);
  await click("本批全部允许请求");
  await localPreview();await confirm(5);
  await page.getByText("封面与附帧",{exact:true}).waitFor();
  await click("发送第 1 组");
  await page.getByText("D · 附帧 2（1.457 秒） · 构图、主体清晰").waitFor();
  const history=page.getByRole("region",{name:"复评任务"});
  await history.getByText(/C · 组内原第 2 项 · shot0\.jpg/).first().waitFor();
  await history.getByText(/D · 组内原第 1 项 · shot0\.jpg/).first().waitFor();
  await back();
  await click("清空勾选");
  await prepare();
  await page.getByText("本批已选 0 帧").waitFor();
  await click("设置与限额");
  await click("更换凭据");await click("断开并删除凭据…");await click("确认断开");
  await click("重试清理凭据");
  await set({lostClear:true});
  await click("清除复评缓存…");await click("确认清除缓存");
  await page.getByText(/模拟清理回执丢失/).waitFor();
  assert.equal(await history.count(),0);
  await set({lostClear:false});
  await click("重新读取复评状态");
  await page.getByText(/尚无复评记录/).waitFor();
  await click("清除复评缓存…");await click("确认清除缓存");
  await set({delayPreview:true});
  await click("预演本批 8 组");await page.waitForFunction(()=>window.finishPreview);
  const count=(await calls("review_end")).length;
  await back();
  await page.evaluate(()=>window.finishPreview());
  await page.waitForFunction(count=>window.calls.filter(r=>r.action==="review_end").length>count,count);
  assert.equal((await calls("review_advance")).length,9);
  const all = await page.evaluate(()=>window.calls.filter(r=>r.action.startsWith("review_")));
  assert.ok(all.every(r=>r.session==="own" && r.operation_id));
  assert.equal(new Set(all.map(r=>r.operation_id)).size,all.length);
  assert.doesNotMatch(JSON.stringify(all),/data:image|https?:\/\/|\.jpg|"key"|secret|Bearer/);
  assert.deepEqual(await page.evaluate(()=>window.fail),[]);
  assert.deepEqual(external,[]);
  assert.deepEqual(errors,[]);
  console.log("DeepSeek mock static and motion previews, manual grants, frame removal, billing and cancellation passed");
} catch (error) {
  console.error(await page.locator(".review-sheet [role=alert]").allTextContents(),errors);
  throw error;
} finally {
  await browser.close();
}
