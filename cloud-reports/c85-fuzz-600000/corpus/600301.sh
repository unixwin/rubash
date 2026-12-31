x=a
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    :
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          [ab]*)
            if ! false; then
              printf '%s ' "17:$x:$i:$j" >&2
              :
            else
              echo "no:$x"
            fi
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    if (( i > 1 )); then break 2; fi
  done
done
