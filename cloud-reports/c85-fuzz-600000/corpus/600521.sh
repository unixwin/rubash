x=a
case "$x" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          x+=a
          if (( $# == 0 )); then
            (
              (
                printf '%s\n' "97:$x:$i:$j"
                (( n % 2 ))
              ) &
              wait "$!"
              echo "wait:$?"
            )
          else
            echo "no:$x"
          fi
          if (( i == 2 )); then break; fi
        done
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
