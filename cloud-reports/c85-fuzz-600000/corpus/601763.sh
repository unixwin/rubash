x=b
(
  set -m
  (
    if [[ -n $x ]]; then
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x$i" in
            a*|b*)
              trap 'echo "RETURN:$?:$x" >&2' RETURN
              {
                read -r v
                (( n+=1 ))
                printf '<%s>\n' "66:$?:$x" >&2
                false
              } >out 2>&1 <<<"in-$x"
              echo "fd:$?"
              cat out
              trap - RETURN
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          return "$?"
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
