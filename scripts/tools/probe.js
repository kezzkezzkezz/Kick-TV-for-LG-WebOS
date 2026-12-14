
process.env.KICKTV_HOST='tizen';
var h=require('/media/developer/apps/usr/palm/services/com.barisahmet.kicktv.service/service.js').handlers;
var paths=process.argv.slice(2);
(function next(){var p=paths.shift(); if(!p) return;
 var host=null; if(p.indexOf('@')>0){host=p.split('@')[0];p=p.split('@')[1];}
 h.fetch({payload:{path:p},respond:function(r){console.log('=== '+p+' -> '+(r.status||r.error)+' len '+(r.body||'').length); console.log((r.body||'').slice(0,700)); next();}});
})();
