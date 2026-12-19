(() => {
"use strict";
const apiBase=(window.ROOMBOOK_CONFIG?.API_BASE_URL||"").replace(/\/+$/,"");
const $=id=>document.getElementById(id);
function notice(message,type="success"){const e=$("notice");e.textContent=message;e.className=type}
function esc(v){return String(v??"").replace(/[&<>"']/g,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}[c]))}
async function request(path,options={}){
 if(!apiBase||apiBase.includes("REPLACE_WITH_API_ID"))throw new Error("Cal configurar la URL d'API Gateway a config.js.");
 const response=await fetch(apiBase+path,{...options,headers:{"Content-Type":"application/json",...(options.headers||{})}});
 const text=await response.text();let data={};try{data=text?JSON.parse(text):{}}catch(_){data={message:text}}
 if(!response.ok)throw new Error(data?.error?.message||data?.message||`Error HTTP ${response.status}`);
 return data;
}
async function loadRooms(){
 $("rooms").textContent="Carregant sales...";
 const data=await request("/rooms");const rooms=data.rooms||[];
 $("room-count").textContent=rooms.length;
 $("rooms").innerHTML=rooms.length?rooms.map(r=>`<article class="room"><h3>${esc(r.name)}</h3><p>${esc(r.description||"Sala de reunions")}</p><div class="meta"><span>${esc(r.location)}</span><span class="capacity">${esc(r.capacity)} places</span></div></article>`).join(""):"No hi ha sales disponibles.";
 $("room_id").innerHTML='<option value="">Selecciona una sala</option>'+rooms.map(r=>`<option value="${r.id}">${esc(r.name)} (${r.capacity} places)</option>`).join("");
 $("api-status").textContent="API connectada";
}
async function loadReservations(){
 const date=$("reservation-date").value;const data=await request("/reservations"+(date?"?date="+encodeURIComponent(date):""));
 const rows=data.reservations||[];
 $("reservations").innerHTML=rows.length?rows.map(r=>`<div class="reservation"><div><strong>${esc(r.room_name)}</strong><br><small>${esc(r.name)} · ${esc(r.email)}<br>${esc(r.date)}</small></div><div class="rtime">${esc(r.start_time)}–${esc(r.end_time)}</div></div>`).join(""):"No hi ha reserves per a aquesta consulta.";
}
function initDate(){const d=new Date();const s=new Date(d-d.getTimezoneOffset()*60000).toISOString().slice(0,10);$("date").min=s;$("date").value=s;$("reservation-date").value=s}
document.addEventListener("DOMContentLoaded",async()=>{
 initDate();
 $("refresh-rooms").onclick=()=>loadRooms().catch(e=>notice(e.message,"error"));
 $("refresh-reservations").onclick=()=>loadReservations().catch(e=>notice(e.message,"error"));
 $("reservation-date").onchange=()=>loadReservations().catch(e=>notice(e.message,"error"));
 $("reservation-form").onsubmit=async ev=>{
  ev.preventDefault();
  const payload={room_id:Number($("room_id").value),name:$("name").value.trim(),email:$("email").value.trim(),date:$("date").value,start_time:$("start_time").value,end_time:$("end_time").value};
  try{const result=await request("/reservations",{method:"POST",body:JSON.stringify(payload)});notice(`Reserva confirmada. Número: ${result.reservation.id}`);$("reservation-form").reset();await loadReservations()}
  catch(e){notice(e.message,"error")}
 };
 try{await loadRooms();await loadReservations()}catch(e){$("api-status").textContent="Error de connexió";notice(e.message,"error")}
});
})();
