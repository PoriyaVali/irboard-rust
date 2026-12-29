'use strict';
const $=selector=>document.querySelector(selector);
const el=(tag,text)=>{const node=document.createElement(tag);node.textContent=text;return node};
const money=n=>Number(n).toLocaleString('fa-IR')+' ریال';
let key='', tab='goods', sequence=0;
function clear(){
  key='';sequence++;$('dialog').close();$('#auth').reset();
  for(const s of ['#items','#pending','#user','#balance','#fields'])$(s).replaceChildren();
  $('#app').hidden=true;$('#login').hidden=false;
}
async function api(path,body){
  const response=await fetch('/api/v1/'+path,{method:body?'POST':'GET',cache:'no-store',
    headers:{Authorization:'Bearer '+key,'Content-Type':'application/json'},body:JSON.stringify(body)});
  const result=await response.json();
  if(response.status===403) clear();
  if(!response.ok)throw Error(result.message||'درخواست انجام نشد');
  return result.data;
}
function error(e){
  $('#error').textContent=e.message;
  $('#toast').textContent=e.message;$('#toast').hidden=false;
  setTimeout(()=>$('#toast').hidden=true,4000);
}
function dialog(title,lines,action,withCode=false){
  $('#editor h2').textContent=title;$('#editor small').textContent='';
  $('#fields').replaceChildren(...lines.map(line=>el('p',line)));
  if(withCode){
    const code=el('input','');code.name='giftcard';code.placeholder='کد هدیه';code.required=true;$('#fields').append(code);
  }
  $('#save').hidden=!action;
  $('#editor').onsubmit=async e=>{
    e.preventDefault();
    if(!action||$('#save').disabled)return;
    $('#save').disabled=true;
    try{
      await action(Object.fromEntries(new FormData(e.target)));
      $('dialog').close();await load();
    }catch(e){$('#editor small').textContent=e.message;await load().catch(error)}
    finally{$('#save').disabled=false}
  };
  $('dialog').showModal();
}
function button(card,label,action){
  const b=el('button',label);b.onclick=()=>Promise.resolve(action()).catch(error);card.append(b);
}
function card(title,desc,parent='#items'){
  const a=el('article','');a.append(el('h2',title),el('p',desc));$(parent).append(a);return a;
}
async function pay(trade){
  await api('user/order/checkout',{trade_no:trade,method:1});tab='library';
}
async function load(){
  const seq=++sequence;
  const paths={wallet:'order/getPaymentMethod',library:'product/purchases',goods:'product/fetch',apps:'appstore/list'};
  const [user,orders,items]=await Promise.all([api('user/info'),api('user/order/fetch?status=0'),paths[tab]?api('user/'+paths[tab]):null]);
  if(seq!==sequence)return;
  $('#app').hidden=false;$('#login').hidden=true;$('#auth').reset();
  $('#user').textContent=user.email;$('#balance').textContent='اعتبار حساب · '+money(user.balance);
  $('#items').replaceChildren();$('#pending').replaceChildren();
  document.querySelectorAll('nav button').forEach(node=>node.classList.toggle('on',node.id===tab));
  for(const o of orders.filter(o=>o.is_product)){
    const a=card('سفارش باز · '+o.plan.name,money(o.total_amount),'#pending');
    button(a,'پرداخت از اعتبار',()=>dialog('پرداخت',[o.plan.name,money(o.total_amount)],()=>pay(o.trade_no)));
    button(a,'لغو سفارش',()=>dialog('لغو سفارش',[o.plan.name],()=>api('user/order/cancel',{trade_no:o.trade_no})));
  }
  if(tab==='wallet'){
    if(items.some(item=>item.id===3)){
      const wallet=card('کارت به کارت','پس از بررسی واریز توسط مدیر، مبلغ به اعتبار حساب اضافه می‌شود.');
      button(wallet,'شارژ کیف پول',()=>{
        dialog('شارژ کیف پول',['مبلغ را به ریال وارد کنید.'],async form=>{
          await api('user/order/save',{plan_id:0,deposit_amount:form.deposit_amount});
        });
        const input=el('input','');
        Object.assign(input,{type:'number',min:'1',max:'1000000000000',required:true,name:'deposit_amount',placeholder:'مبلغ (ریال)'});
        $('#fields').append(input);
      });
      for(const o of orders.filter(o=>o.period==='deposit')){
        const trade_no=o.trade_no;
        const a=card('درخواست شارژ',money(o.total_amount));
        const claim=o.card_payment;
        if(claim?.status==='claimed'){
          a.append(el('p','در انتظار بررسی مدیر. دوباره واریز نکنید.'));
          continue;
        }
        if(claim?.status==='rejected')a.append(el('p','رد شده · '+claim.reject_reason));
        if(claim?.status==='expired')a.append(el('p','مهلت ثبت واریز تمام شده است.'));
        if(claim)a.append(el('p','اگر مبلغ را واریز کرده‌اید، برای پیگیری با پشتیبانی تماس بگیرید و دوباره واریز نکنید.'));
        button(a,'لغو درخواست',()=>dialog('لغو درخواست',['فقط در صورتی لغو کنید که واریزی انجام نداده‌اید.'],()=>api('user/order/cancel',{trade_no})));
        button(a,'اطلاعات واریز',async()=>{
          const info=await api('user/order/checkout',{trade_no,method:3});
          if(!info.can_claim){
            dialog('در انتظار بررسی',['واریز مجدد انجام ندهید.',info.tracking_number||'']);
            return;
          }
          dialog('ثبت واریز',[money(info.amount),info.card_holder,info.card_number,
            'شماره پیگیری را پس از واریز وارد کنید. مهلت ثبت به دقیقه '+Math.ceil(info.remaining_seconds/60)],
            form=>api('user/card-payment/claim',{trade_no,tracking_number:form.tracking_number}));
          const input=el('input','');
          Object.assign(input,{name:'tracking_number',required:true,inputMode:'numeric',pattern:'[0-9]{4,30}',placeholder:'شماره پیگیری با ارقام انگلیسی'});
          $('#fields').append(input);
        });
      }
    }else card('شارژ کیف پول','کارت به کارت در حال حاضر فعال نیست.');
  }
  if(tab==='goods')for(const item of items){
    const a=card(item.name,item.category+' · '+(item.delivery==='manual'?'تحویل دستی':'تحویل خودکار'));
    if(item.description)a.append(el('p',item.description));
    a.append(el('b',money(item.price)));
    if(!item.in_stock){a.append(el('p','ناموجود'));continue}
    button(a,'خرید',()=>dialog('خرید از اعتبار حساب',[item.name,money(item.price)],async()=>{
      if(user.balance<item.price)throw Error('اعتبار حساب کافی نیست');
      const trade=await api('user/product/order',{product_id:item.id});
      await pay(trade);
    }));
  }
  if(tab==='library')for(const order of items){
    const a=card(order.name,order.status==='waiting'?'در انتظار تحویل':'تحویل شده');
    if(order.status==='delivered')button(a,'مشاهده خرید',async()=>{
      const item=await api('user/product/delivery?trade_no='+encodeURIComponent(order.trade_no));
      dialog(order.name,item.delivery.fields.map(f=>f.value));
    });
  }
  if(tab==='apps')for(const category of items.categories)for(const app of category.apps){
    const a=card(app.name,category.title+' · '+(app.version||''));
    const link=el('a','دانلود');link.href=app.downloadUrl;link.rel='noreferrer';a.append(link);
  }
  if(tab==='telegram'){
    if(user.telegram_id)button(card('تلگرام','حساب متصل است'),'قطع اتصال',()=>dialog('قطع اتصال',[],()=>api('user/unbindTelegram')));
    else{
      const bot=card('اتصال تلگرام','لینک خصوصی فقط پنج دقیقه اعتبار دارد. آن را برای دیگران ارسال نکنید.');
      button(bot,'ساخت پیوند یک‌بارمصرف',async()=>{
        const {url}=await api('user/telegram/link',{});
        const a=el('a','باز کردن ربات در تلگرام');a.href=url;a.rel='noreferrer';a.target='_blank';
        bot.querySelector('button').replaceWith(a);
      });
    }
  }
  if(tab==='gifts')button(card('کارت هدیه','برای استفاده، کد را وارد کنید.'),'ثبت کد',()=>dialog('استفاده از کارت هدیه',[],form=>api('user/redeemgiftcard',form),true));
  if(!$('#items').children.length)$('#items').append(el('p','هنوز موردی در این بخش وجود ندارد.'));
}
$('#auth').onsubmit=async e=>{
  e.preventDefault();$('#error').textContent='';
  try{key=(await api('passport/auth/login',Object.fromEntries(new FormData(e.target)))).auth_data;await load()}
  catch(e){error(e)}
};
document.querySelectorAll('nav button').forEach(b=>b.onclick=()=>{tab=b.id;load().catch(error)});
$('#exit').onclick=async()=>{try{await api('user/logout',{})}finally{clear()}};
$('#close').onclick=()=>$('dialog').close();
$('dialog').onclose=()=>$('#fields').replaceChildren();
$('#refresh').onclick=()=>load().catch(error);
