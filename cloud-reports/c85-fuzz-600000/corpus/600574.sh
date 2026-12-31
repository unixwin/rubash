x=b
for ((i=1;i<=2;i++)); do
  for j in a b; do
    if (( i == 2 )); then continue 2; fi
    [[ -n $x ]] && {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          x+=z
          printf '%s\n' "62:$?:$x"
          (exit 6)
          return 0
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
    } || echo "fallback:$?"
    :
  done
done
