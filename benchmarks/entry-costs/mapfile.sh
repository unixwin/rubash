mcb() { :; }; ma=()
for ((__bs_i=0; __bs_i<32; __bs_i++)); do
mapfile -C mcb -c 1 -t ma < <(printf 'a\nb\nc\n')
done
unset __bs_i
