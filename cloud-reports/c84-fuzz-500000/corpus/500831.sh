x='a b a'
for i in d/a*$((1 % 2 + 1))* "$((${u:-3} % 3))" "${x/a/${n:-Z}}"; do printf '<%s>\n' "$i"; done
