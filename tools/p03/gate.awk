# SPDX-License-Identifier: GPL-2.0-or-later
BEGIN { FS=OFS="\t"; print "scenario", "metric", "c", "nsh", "budget", "decision" }
$1=="first" && $6=="first_us" {
    first_total[$2,$3]=$4; first_failed[$2,$3]=$5
}
$1=="warm" && ($3=="c" || $3=="nsh") {
    n[$2,$3,$6]=$7; value[$2,$3,$6]=($6=="peak_rss_bytes" || $6=="idle_tty_bytes")?$10:$9
    if ($6 == "first_us") { fail[$2,$3]=$5; total[$2,$3]=$4; scenarios[$2]=1 }
}
END {
    for (s in scenarios) {
        print s,"first_observation_failures",first_failed[s,"c"],first_failed[s,"nsh"],0,(first_total[s,"c"]==1 && first_total[s,"nsh"]==1 && !first_failed[s,"c"] && !first_failed[s,"nsh"])?"pass":"fail"
        gate(s,"first_us")
        if (s !~ /^(merge|pipe|raw|rev)$/) gate(s,"response_us")
        if (s ~ /^(pipe|raw|rev)$/) gate(s,"recovery_us")
        if (s ~ /^(large-)?split$/) gate(s,"focus_diff_us")
        gate(s,"peak_rss_bytes")
        gate(s,"idle_tty_bytes")
        gate(s,"idle_cpu_ppm")
        gate(s,"git_total_us")
        for (j=1; j<=3; j++) gate(s, (j==1?"startup":(j==2?"action":"idle")) "_sampled_rss_bytes")
        print s,"functional_failures",fail[s,"c"],fail[s,"nsh"],0,(total[s,"c"]==30 && total[s,"nsh"]==30 && !fail[s,"c"] && !fail[s,"nsh"])?"pass":"fail"
    }
}
function gate(s,m,  c,p,b,a) {
    c=value[s,"c",m]; p=value[s,"nsh",m]
    b=""; a="recorded"
    if (m=="first_us") b=max(c*1.25,c+50000)
    if (m=="response_us" || m=="focus_diff_us" || m=="recovery_us") b=min(50000,c+16000)
    if (m=="peak_rss_bytes") b=max(c*2,c+32*1024*1024)
    if (b!="") a=p<=b?"pass":"fail"
    if (n[s,"c",m]!=30 || n[s,"nsh",m]!=30) a="incomplete"
    print s,m,c,p,b,a
}
function max(a,b) { return a>b?a:b }
function min(a,b) { return a<b?a:b }
