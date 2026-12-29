'use strict';
const $ = selector => document.querySelector(selector);
const el = (tag, text) => {
  const n = document.createElement(tag);
  n.textContent = text;
  return n;
};
const fmt = n => Number(n).toLocaleString('fa-IR');
const date = t => t ? new Date(t*1000).toLocaleDateString('fa-IR') : '—';
const amount = n => fmt(n)+' ریال';
const state = n => n ? 'فعال' : 'غیرفعال';
const claimLabels={pending:'در انتظار واریز',claimed:'نیاز به بررسی',expired:'منقضی',cancelled:'لغو شده',rejected:'رد شده',verified_full:'تأیید شده',verified_excess:'واریز بیشتر',verified_partial:'واریز کمتر'};
const pages = {
  'card-payment':['کارت به کارت','⇆',{email:'کاربر',expected_amount:['مبلغ سفارش',amount],tracking_number:'پیگیری کاربر',status:['وضعیت',s=>claimLabels[s]],actual_amount:['واریز تأییدشده',v=>v?amount(v):'—']}],
  user:['کاربران','◎',{email:'ایمیل',plan:'پلن',balance:['اعتبار',amount],expired_at:['انقضا',date],banned:['وضعیت',n=>n?'مسدود':'فعال']},['ساخت کاربر','generate',{email:'ایمیل',password:'رمز عبور اولیه'}]],
  'server/v2node':['نودها','⊙',{name:'نام نود',plans:['پلن‌ها',fmt],traffic:['مصرف امروز (بایت)',fmt],last_seen:['آخرین دریافت تنظیمات',t=>t?new Date(t*1000).toLocaleString('fa-IR'):'—'],enabled:['وضعیت',state]}],
  plan:['پلن‌ها','◇',{name:'نام پلن',transfer_enable:['حجم (GiB)',fmt],month_price:['قیمت',amount],enabled:['وضعیت',state]},['ساخت پلن','save',{name:'نام پلن',transfer_enable:'حجم (GiB)',month_price:'قیمت ماهانه (ریال)'}]],
  order:['سفارش‌ها','▤',{email:'کاربر',name:'پلن',total_amount:['مبلغ',amount],status:['وضعیت',n=>['در انتظار','در حال پردازش','لغوشده','پرداخت‌شده'][n]],created_at:['تاریخ',date],trade_no:'شماره سفارش'}],
  ledger:['تراکنش‌ها','⇄',{email:'کاربر',amount:['مبلغ',amount],reference:'مرجع',created_at:['تاریخ',date]}],
  invite:['دعوت‌ها','↗',{code:'کد',email:'دعوت‌کننده',registrations:['ثبت‌نام',fmt],rate:['درصد پاداش',fmt]},['تنظیم پاداش','rate',{rate:'درصد پاداش از خریدهای بعدی (۰ تا ۵۰)'}]],
  giftcard:['کارت هدیه','☆',{code:'کد هدیه',type:['نوع',n=>['','اعتبار','روز','حجم','بازنشانی','پلن'][n]],value:['مقدار',fmt],remaining:['باقی‌مانده',fmt]},['ساخت کارت','generate',{type:'نوع (۱ اعتبار، ۲ روز، ۳ حجم، ۴ بازنشانی، ۵ پلن)',value:'مقدار (ریال، روز، GiB، صفر یا تعداد روز پلن)',plan_id:'شناسه پلن فقط برای نوع ۵',limit_use:'تعداد استفاده'}]],
  product:['کالاها','▣',{name:'نام',category:'دسته',price:['قیمت',amount],delivery:'تحویل',stock:['موجودی',fmt],enabled:['وضعیت',state]},['ساخت محصول','save',{name:'نام محصول',category:'دسته',price:'قیمت (ریال)',delivery:'تحویل خودکار (auto) یا دستی (manual)'}]],
  deliveries:['تحویل کالا','✓',{name:'محصول',user_id:['شناسه کاربر',fmt],trade_no:'شماره سفارش',delivered_at:['تاریخ تحویل',date]}],
  coupon:['تخفیف‌ها','%',{code:'کد',percent:['درصد',fmt],uses:['رزرو یا مصرف',fmt],enabled:['وضعیت',state]},['ساخت کد','generate',{code:'کد تخفیف',percent:'درصد تخفیف'}]],
  ticket:['تیکت‌ها','◌',{email:'کاربر',subject:'موضوع',updated_at:['آخرین تغییر',date],status:['وضعیت',n=>n?'بسته':'باز']}],
  notice:['اطلاعیه‌ها','◈',{title:'عنوان',content:'متن',created_at:['تاریخ',date]},['انتشار اطلاعیه','save',{title:'عنوان',content:'متن اطلاعیه'}]],
  apps:['برنامه‌ها','⇩',{name:'نام برنامه',category:'دسته',version:'نسخه',downloadUrl:'دانلود'},['ثبت برنامه','appstore/save-app',{name:'نام برنامه',category:'دسته (android یا windows)',version:'نسخه',downloadUrl:'نشانی HTTPS دانلود'}]],
  banners:['بنرها','▧',{title:'عنوان',image:'تصویر',link:'پیوند'},['ثبت بنر','appstore/save-banner',{title:'عنوان',image:'نشانی HTTPS تصویر',link:'پیوند HTTPS'}]],
  knowledge:['راهنما','▥',{category:'دسته',title:'عنوان',body:'متن',visible:['نمایش',state]},['افزودن راهنما','save',{category:'دسته',title:'عنوان',body:'متن راهنما'}]],
  audit:['فعالیت مدیر','◷',{action:'عملیات',target:'شناسه هدف',created_at:['زمان',t=>new Date(t*1000).toLocaleString('fa-IR')]}]
};
let key='', page='user', records=[], sequence=0, timer;
function logout(){
  key=''; sequence++; records=[]; $('dialog').close(); $('#app').hidden=true;
  $('#login').hidden=false; $('#error').textContent='';
  for(const s of ['tbody','#stats','#fields']) $(s).replaceChildren();
  $('#auth').reset(); $('#auth input').focus();
}
function toast(message){
  clearTimeout(timer);
  $('#toast').textContent=message;
  $('#toast').hidden=false;
  timer=setTimeout(()=>$('#toast').hidden=true,3500);
}
async function api(path,body){
  const response=await fetch('/api/v1/admin/'+path,{
    method:body?'POST':'GET',headers:{Authorization:'Bearer '+key,'Content-Type':'application/json'},
    body:JSON.stringify(body),cache:'no-store'
  });
  if(response.status===403){
    logout(); $('#error').textContent='کلید نامعتبر یا منقضی است.';
    throw Error($('#error').textContent);
  }
  const result=await response.json();
  if(!response.ok) throw Error(result.message || 'درخواست ناموفق بود');
  return result.data;
}
function edit(title,route,fields={},defaults={},comments=[]){
  const form=$('#editor');
  $('#fields').replaceChildren();
  $('#editor h2').textContent=title;
  $('#editor small').textContent='';
  for(const text of comments) $('#fields').append(el('p',text));
  for(const [name,label] of Object.entries(fields)){
    const input=document.createElement(['body','content','message','feed','text','value'].includes(name)?'textarea':'input');
    if(['password','email'].includes(name)){input.type=name; input.autocomplete=name==='password'?'new-password':'off';}
    input.name=name; input.required=!(page==='giftcard'&&name==='plan_id'); input.maxLength=2000;
    if(['amount','transfer_enable','month_price','percent','plan_id'].includes(name)){
      input.type='number'; input.min=name==='month_price'?0:1;
      if(name==='percent') input.max=100;
    }
    const wrapper=el('label',label);
    wrapper.append(input); $('#fields').append(wrapper);
  }
  $('#save').hidden=!route;
  $('#save').textContent=title;
  form.onsubmit=async e=>{
    e.preventDefault();
    if(!route||$('#save').disabled)return;
    $('#save').disabled=true;
    try{
      await api(route,{...defaults,...Object.fromEntries(new FormData(form))});
      $('dialog').close(); toast('تغییرات ثبت شد'); await load();
    }catch(e){$('#editor small').textContent=e.message;}
    finally{$('#save').disabled=false;}
  };
  $('dialog').showModal();
}
function actions(row){
  const cell=el('td','');
  const {id}=row;
  function button(label,fn,warn=false){
    const b=el('button',label); if(warn)b.className='warn';
    b.onclick=()=>Promise.resolve(fn()).catch(e=>toast(e.message)); cell.append(b);
  }
  const change=(label,method,params={},warn=false)=>button(label,()=>edit(label,page+'/'+method,{}, {id,...params},[row.email||row.title||row.name||row.code||row.subject,'شناسه '+fmt(id)]),warn);
  if(page==='card-payment'&&row.status==='claimed'){
    const summary=[row.email,amount(row.expected_amount),'پیگیری کاربر '+(row.tracking_number||'—'),'فقط پس از تطبیق با گردش حساب بانکی تأیید کنید.'];
    if(row.has_receipt)button('رسید',async()=>{
      const proof=await api('card-payment/detail?id='+id);
      edit('تصویر رسید',null,{}, {},summary);
      const img=document.createElement('img');img.src=proof.receipt;img.width=280;img.alt='رسید کاربر';$('#fields').append(img);
    });
    const bank_reference='شناسه یکتای تراکنش در بانک';
    button('تأیید کامل',()=>edit('تأیید کامل','card-payment/verify-full',{bank_reference},{id},summary));
    button('مبلغ متفاوت',()=>edit('تأیید مبلغ واقعی','card-payment/verify-different',{bank_reference,actual_amount:'مبلغ واریزی (ریال)'},{id},summary));
    button('رد واریز',()=>edit('رد واریز','card-payment/reject',{reason:'علت رد'},{id},summary),true);
  }
  if(page==='user'){
    button('افزایش اعتبار',()=>edit('افزایش اعتبار','user/credit',{amount:'مبلغ (ریال)',reference:'شماره رسید یکتا'},{id},[row.email]));
    button('اشتراک',()=>edit('ثبت فایل اشتراک','user/feed',{feed:'محتوای جدید اشتراک'},{id},[row.email]));
    change(row.banned?'رفع مسدودی':'مسدود کردن','ban',{banned:1-row.banned},!row.banned);
  }
  if(page==='server/v2node'){
    const bindings = async ()=>(await api('server/v2node/plans?id='+id)).map(
      m=>m.name+' · '+fmt(m.plan_id)+' · '+m.host);
    button('اتصال پلن',async()=>edit('اتصال پلن','server/v2node/bind',
      {plan_id:'شناسه پلن',host:'دامنه یا IPv4 عمومی نود'},{id},[row.name,...await bindings()]));
    if(row.plans)button('حذف اتصال',async()=>edit('حذف اتصال','server/v2node/unbind',
      {plan_id:'شناسه پلن'},{id},[row.name,...await bindings()]),true);
  }
  if(['plan','coupon','server/v2node'].includes(page))change(row.enabled?'غیرفعال کردن':'فعال کردن',page==='coupon'?'show':'update',{enabled:1-row.enabled});
  if(page==='giftcard'&&row.remaining)change('ابطال','drop',{},true);
  if(page==='order'&&!row.status)change('لغو سفارش','cancel',{},true);
  if(['apps','banners'].includes(page)){
    const kind=page==='apps'?'app':'banner';
    button('ویرایش',()=>{
      const add=pages[page][3];
      edit('ذخیره',add[1],add[2],{...row});
      for(const k of Object.keys(add[2])) $('#editor').elements.namedItem(k).value=row[k]??'';
    });
    button('حذف',()=>edit('حذف','appstore/delete-'+kind,{},{id},[row.title||row.name]),true);
  }
  if(page==='product'&&row.enabled){
    if(row.delivery==='auto')button('افزودن موجودی',()=>edit('ثبت موجودی','product/import',{text:'هر سطر یک مورد برای تحویل'},{product_id:id},[row.name]));
    change('توقف فروش','drop',{},true);
  }
  if(page==='deliveries'&&!row.delivered_at)button('تحویل',()=>edit('ثبت تحویل','product/deliver',{value:'محتوای تحویل'},{trade_no:row.trade_no},[row.name,row.trade_no]));
  if(page==='ticket'){
    button('گفت‌وگو',async()=>{
      const ticket=await api('ticket/fetch?id='+id);
      edit(ticket.status?'گفت‌وگو':'ارسال پاسخ',ticket.status?null:'ticket/reply',ticket.status?{}:{message:'پاسخ مدیر'},{id},
        [ticket.subject,...ticket.message.map(m=>(m.user_id?'کاربر — ':'مدیر — ')+m.message)]);
    });
    if(!row.status)change('بستن تیکت','close',{},true);
  }
  if(page==='knowledge')change(row.visible?'پنهان کردن':'نمایش','show',{visible:1-row.visible});
  if(['notice','knowledge'].includes(page)){
    button('مشاهده',()=>edit(row.title,null,{},{},[row.content||row.body]));
    change('حذف','drop',{},true);
  }
  return cell;
}
function draw(){
  const cols=pages[page][2], query=$('#q').value.trim().toLowerCase();
  const data=records.filter(r=>Object.values(r).some(x=>String(x).toLowerCase().includes(query)));
  const header=el('tr','');
  const buttons=!['audit','ledger','invite'].includes(page);
  for(const label of ['شناسه',...Object.values(cols),...(buttons?['عملیات']:[])])header.append(el('th',Array.isArray(label)?label[0]:label));
  $('thead').replaceChildren(header);
  $('tbody').replaceChildren();
  for(const row of data){
    const tr=el('tr',''); tr.append(el('td',fmt(row.id)));
    for(const [k,col] of Object.entries(cols)){
      const text=Array.isArray(col)?col[1](row[k]):row[k]??'—';
      const td=el('td',text); td.dir='auto'; td.title=text; tr.append(td);
    }
    if(buttons)tr.append(actions(row));
    Array.from(tr.children).forEach((cell,i)=>cell.dataset.label=header.children[i].textContent);
    $('tbody').append(tr);
  }
  $('#empty').hidden=data.length>0;
  $('#empty').textContent=query?'نتیجه‌ای پیدا نشد':'هنوز موردی ثبت نشده است.';
}
async function load(){
  const seq=++sequence;
  const [stats,list]=await Promise.all([api('stat/getStat'),api(page==='card-payment'?'card-payment/list':page==='deliveries'?'product/deliveries':['apps','banners'].includes(page)?'appstore/list':page+'/fetch')]);
  if(seq!==sequence)return;
  records=page==='apps'?list.categories.flatMap(c=>c.apps):page==='banners'?list.banners:list;
  $('#login').hidden=true; $('#app').hidden=false; $('#auth').reset();
  $('#stats').replaceChildren();
  for(const [label,n] of [['کل کاربران',stats.users],['اشتراک فعال',stats.active],['تیکت باز',stats.tickets],['فروش (ریال)',stats.sales]]){
    const card=el('div',label); card.className='metric'; card.append(el('strong',fmt(n))); $('#stats').append(card);
  }
  const [label,,,add]=pages[page];
  $('#title').textContent=label; $('#list').textContent='فهرست '+label;
  $('#add').hidden=!add;
  if(add){
    $('#add').textContent='+ '+add[0];
    $('#add').onclick=()=>edit(add[0],add[1].includes('/')?add[1]:page+'/'+add[1],add[2]);
  }
  document.querySelectorAll('nav button').forEach(n=>n.classList.toggle('on',n.dataset.page===page));
  draw();
}
for(const [id,[name,icon]] of Object.entries(pages)){
  const b=el('button',name); b.prepend(el('b',icon)); b.dataset.page=id;
  b.onclick=()=>{page=id; $('#q').value=''; records=[]; $('tbody').replaceChildren(); $('#add').hidden=true; load().catch(e=>toast(e.message));};
  $('nav').append(b);
}
$('#auth').onsubmit=e=>{
  e.preventDefault(); key=$('#auth input').value.trim();
  load().catch(e=>$('#error').textContent=e.message);
};
$('#exit').onclick=logout;
$('#q').oninput=draw;
$('#reload').onclick=()=>load().catch(e=>toast(e.message));
$('dialog').onclose=()=>$('#fields').replaceChildren();
$('#close').onclick=()=>$('dialog').close();
