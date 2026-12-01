# SPDX-License-Identifier: GPL-2.0-or-later
BEGIN {
    FS = OFS = "\t"
    print "scenario", "implementation", "warm_n", "failed_n", "failure_rate", "first_n", "first_p50_us", "first_p95_us", "response_n", "response_p50_us", "response_p95_us"
}
NR > 1 && $1 > 0 {
    key = $2 SUBSEP $3
    if (!count[key]++) order[++groups] = key
    if ($12 != "true" || $14 != 0) {
        failed[key]++
        next
    }
    if ($4 != "") first[key, ++first_n[key]] = $4
    if ($5 != "") response[key, ++response_n[key]] = $5
}
function quantile(values, key, n, q,    rank, i, j, lower) {
    if (!n) return ""
    rank = int((n*q+99)/100)
    for (i=1; i<=n; i++) {
        lower = 1
        for (j=1; j<=n; j++)
            if (values[key,j]+0 < values[key,i]+0 || (values[key,j]+0 == values[key,i]+0 && j<i)) lower++
        if (lower == rank) return values[key,i]
    }
}
END {
    for (i=1; i<=groups; i++) {
        key = order[i]
        split(key, names, SUBSEP)
        print names[1], names[2], count[key], failed[key]+0, failed[key]/count[key], \
            first_n[key]+0, quantile(first,key,first_n[key],50), quantile(first,key,first_n[key],95), \
            response_n[key]+0, quantile(response,key,response_n[key],50), quantile(response,key,response_n[key],95)
    }
}
