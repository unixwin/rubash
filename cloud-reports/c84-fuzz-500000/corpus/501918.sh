n=5
x='a:b:c'
r=x
for i in $(cat <(printf '%s:' Ld/*/${u:-[ab]?}.?xtR d/a*$(((0 + n) % 2 + 1)).*)) "${!r}" d/${u:-a' '*}*; do printf '<%s>\n' "$i"; done
