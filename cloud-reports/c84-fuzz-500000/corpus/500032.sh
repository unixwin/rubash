a=('' 'a*' 'a:a')
x='a/a.b'
shopt -s nullglob
cat < <(printf '%s\n' ${a[$((4 % 3))%3]} ${x/%[ab]/${n:-Z}} d/*/${u:-[!b]*}.*)
