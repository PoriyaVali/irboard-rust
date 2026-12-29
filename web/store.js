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
  const paths={library:'product/purchases',goods:'product/fetch',apps:'appstore/list'};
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
