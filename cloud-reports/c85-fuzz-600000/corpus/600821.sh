x=by
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    echo "iter:$?:$i"
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        case "$x" in
          [ab]*)
            printf '<%s>\n' "39:$?:$x" >&2
            [[ $x = a* ]]
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        return 0
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
    if (( i > 1 )); then continue 2; fi
  done
done
exit "$?"
