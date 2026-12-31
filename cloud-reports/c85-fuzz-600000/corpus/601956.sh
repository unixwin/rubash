x=ax
trap 'echo "RETURN:$?:$x"' RETURN
(
  set -m
  (
    for ((i=1;i<=3;i++)); do
      outer() {
        local x=$1
        inner() {
          local x=$1
          case "$x" in
            a*|b*)
              x+=z
              printf '%s\n' "60:$x:$i:$j"
              [[ $x = a* ]]
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          return "$?"
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
      if (( i > 1 )); then continue; fi
      x+=a
    done
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
trap - RETURN
echo "end:$?:$x"
