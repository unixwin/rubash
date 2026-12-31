n=5
let 'a=n--, b=n++' 'n+=a, b-=n' 'a+=b, a'
printf '%s %s %s %s\n' "$?" "$n" "$a" "$b"
