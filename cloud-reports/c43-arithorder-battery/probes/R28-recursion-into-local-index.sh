i=2
term='a[i++]'
route='term*10+term'
read_pair() {
    local i=0 a=('++k' 'k+=3')
    printf '%s %s %s\n' "$((route))" "$i" "$k"
}
k=3
read_pair
printf '%s %s\n' "$i" "$k"
