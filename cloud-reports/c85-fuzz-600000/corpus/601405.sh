x=b
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          a*|b*)
            (( n+=1 ))
            printf '%s ' "90:$x" >&2
            (exit 2)
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        return 0
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
    trap - ERR
    if (( i == 2 )); then break 2; fi
    :
  done
done
