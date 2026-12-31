g='z*'
a=('' 'a*' 'a:a')
n=5
x='Az ab'
set -- "$(printf '%s\n' d/$(printf %s "$g").* ${a[$(($((n % 3)) & 3))%3]})" "${x/?/${n:-Z}}"
printf '%s\n' "$#" "$@"
