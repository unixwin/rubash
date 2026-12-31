x=a
for ((i=1;i<=2;i++)); do
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    if [[ $x = a* ]]; then
      {
        read -r v
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            case "$x" in
              [ab]*)
                v=$(
                  printf '%s\0' "8:$x"
                  echo "err:$x" >&2
                )
                echo "sub:$?:$v"
              ;;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
            return "$?"
          }
          ! inner b
          echo "fn:$?:$x"
        }
        outer "$x" b
      } 2>out <<<"in-$x"
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
    echo "iter:$?:$i"
  done
done
