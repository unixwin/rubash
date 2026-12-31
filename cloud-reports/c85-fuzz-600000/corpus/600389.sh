x=b
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
(
  set -m
  (
    i=0
    while (( i < 3 )); do
      (( ++i ))
      if [[ $x = b* ]]; then break; fi
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x$i" in
            [ab]*)
              if (( $# == 0 )); then
                x+=z
                printf '<%s>\n' "53:$x:$i:$j" >&2
                (exit 5)
              else
                echo "no:$x"
              fi
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          return 3
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
      echo "iter:$?:$i"
    done
  ) &
  wait -f "$!"
  echo "wait:$?"
)
trap - RETURN
exit "$?"
