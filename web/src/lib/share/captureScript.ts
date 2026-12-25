/**
 * Runs inside a sandboxed page (`allow-scripts`, an origin of its own) and hands the page out as
 * one SVG picture: nothing outside can look into such a frame, so it has to draw itself.
 *
 * The document is copied with its style rules into a `foreignObject`. What only exists while the
 * page runs is written down first: canvases become pictures, animations stop where they are, and
 * form fields keep what was typed. The host only ever uses the result as a picture.
 */
export const CAPTURE_REQUEST = "oort:share:capture";
export const CAPTURE_RESULT = "oort:share:captured";

export const CAPTURE_SCRIPT = `<script>(function(){
"use strict";
var get=HTMLCanvasElement.prototype.getContext;
HTMLCanvasElement.prototype.getContext=function(kind,opts){
  if(/webgl/.test(kind))opts=Object.assign({},opts,{preserveDrawingBuffer:true});
  return get.call(this,kind,opts);
};
var XHTML="http://www.w3.org/1999/xhtml";
function wait(ms){return new Promise(function(r){setTimeout(r,ms);});}
function dataUrl(blob){return new Promise(function(ok,no){var r=new FileReader();r.onload=function(){ok(r.result);};r.onerror=no;r.readAsDataURL(blob);});}
function css(){
  var out="";
  Array.prototype.forEach.call(document.styleSheets,function(sheet){
    try{
      var text=Array.prototype.map.call(sheet.cssRules,function(r){return r.cssText;}).join("\\n");
      out+=sheet.media&&sheet.media.mediaText?"@media "+sheet.media.mediaText+"{"+text+"}\\n":text+"\\n";
    }catch(_){}
  });
  return out.replace(/:root/g,":is(html,._oort)");
}
function clean(el){
  Array.prototype.slice.call(el.attributes||[]).forEach(function(a){
    if(!/^(?:(?:xlink|xml|xmlns):)?[A-Za-z_][\\w.-]*$/.test(a.name)||/^on/i.test(a.name))el.removeAttribute(a.name);
  });
}
async function capture(maxHeight){
  if(document.fonts&&document.fonts.ready)await Promise.race([document.fonts.ready,wait(2000)]);
  try{document.getAnimations().forEach(function(a){try{a.commitStyles();}catch(_){}});}catch(_){}
  var root=document.documentElement,copy=root.cloneNode(true);
  var from=root.querySelectorAll("*"),to=copy.querySelectorAll("*"),drop=[],later=[];
  clean(copy);
  for(var i=0;i<from.length;i++)(function(a,b){
    var tag=a.localName;
    clean(b);
    if(tag==="script"||tag==="style"||tag==="link"||tag==="noscript"||tag==="template"||tag==="base"||tag==="meta"){drop.push(b);return;}
    if(tag==="canvas"){
      var img=document.createElementNS(XHTML,"img");
      try{img.setAttribute("src",a.toDataURL());}catch(_){}
      if(a.className)img.setAttribute("class",a.className);
      if(a.id)img.setAttribute("id",a.id);
      var s=getComputedStyle(a);
      img.setAttribute("style",(a.getAttribute("style")||"")+";width:"+s.width+";height:"+s.height);
      b.replaceWith(img);
    }else if(tag==="textarea")b.textContent=a.value;
    else if(tag==="input"){
      if(a.type==="checkbox"||a.type==="radio"){if(a.checked)b.setAttribute("checked","checked");else b.removeAttribute("checked");}
      else if(a.type!=="password")b.setAttribute("value",a.value);
    }else if(tag==="option"){if(a.selected)b.setAttribute("selected","selected");else b.removeAttribute("selected");}
    else if(tag==="img"){
      b.removeAttribute("srcset");b.removeAttribute("loading");
      var src=a.currentSrc||a.src;
      if(src&&!/^data:/.test(src))later.push(fetch(src).then(function(r){if(!r.ok)throw 0;return r.blob();}).then(dataUrl).then(function(u){b.setAttribute("src",u);}).catch(function(){}));
    }
  })(from[i],to[i]);
  drop.forEach(function(n){n.remove();});
  await Promise.race([Promise.all(later),wait(4000)]);
  var w=root.clientWidth,body=document.body;
  var h=Math.max(innerHeight,root.scrollHeight,body?body.scrollHeight:0);
  h=Math.min(h,maxHeight);
  copy.classList.add("_oort");
  var style=document.createElementNS(XHTML,"style");
  style.textContent=css()+"*,*::before,*::after{animation:none!important;transition:none!important;caret-color:transparent!important}html{display:block;width:"+w+"px;min-height:"+h+"px;overflow:hidden}";
  copy.insertBefore(style,copy.firstChild);
  var xml=new XMLSerializer().serializeToString(copy).replace(/[\\u0000-\\u0008\\u000b\\u000c\\u000e-\\u001f\\ufffe\\uffff]/g,"");
  var size=getComputedStyle(root).fontSize;
  return {svg:'<svg xmlns="http://www.w3.org/2000/svg" width="'+w+'" height="'+h+'" viewBox="0 0 '+w+" "+h+'" style="font-size:'+size+'"><foreignObject x="0" y="0" width="100%" height="100%">'+xml+"</foreignObject></svg>",width:w,height:h};
}
window.addEventListener("message",function(e){
  if(e.source!==parent||!e.data||e.data.type!=="${CAPTURE_REQUEST}")return;
  capture(e.data.maxHeight).then(function(r){
    parent.postMessage(Object.assign({type:"${CAPTURE_RESULT}"},r),"*");
  },function(err){
    parent.postMessage({type:"${CAPTURE_RESULT}",error:String(err&&err.message||err)},"*");
  });
});
})();</script>`;

/** `html` with the capture script ahead of everything else in it. */
export function withCaptureScript(html: string): string {
  const doctype = /^\s*<!doctype[^>]*>/i.exec(html)?.[0] ?? "<!doctype html>";
  return doctype + CAPTURE_SCRIPT + html.replace(/^\s*<!doctype[^>]*>/i, "");
}
