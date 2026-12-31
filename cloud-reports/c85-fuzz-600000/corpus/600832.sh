x=b
(
  (
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x$i" in
            a*|b*)
              x+=z
              printf '<%s>\n' "94:$x:$i:$j"
              (( n % 2 ))
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          return 3
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
      if [[ $x = b* ]]; then continue; fi
      echo "iter:$?:$i"
    done
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
