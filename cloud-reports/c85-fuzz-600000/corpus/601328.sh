x=b
(
  (
    if (( $# == 0 )); then
      outer() {
        local x=$1
        inner() {
          local v=$x
          case "$x$i" in
            a|b?)
              for ((i=1;i<=2;i++)); do
                printf '<%s>\n' "52:$x:$1:$#" >&2
                :
                if [[ $x = b* ]]; then break; fi
                x+=a
              done
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          return 3
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer "$x" b
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
