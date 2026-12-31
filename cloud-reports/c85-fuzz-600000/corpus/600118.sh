x=by
(
  (
    for ((i=1;i<=2;i++)); do
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x$i" in
            a*|b*)
              (( n+=1 ))
              printf '%s ' "30:$x:$1:$#"
              false
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          return "$?"
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
      if [[ $x = b* ]]; then break; fi
      x+=a
    done
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
