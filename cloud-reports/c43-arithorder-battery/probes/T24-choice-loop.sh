n=3 left=0 right=0
for ((i=0; i<4; ++i)); do
    (( n-- > 1 ? (left+=i+1) : (right+=n) ))
    printf '%s/%s/%s\n' "$n" "$left" "$right"
done
