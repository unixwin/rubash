x=by
v=$(
  (
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            for j in a b; do
              echo "iter:$?:$i"
              case "$x" in
                a*|b*)
                  printf '%s\n' "9:$x:$i:$j" >&2
                  :
                ;;&
                b*|*a) echo "also:$?:$x" ;&
                *) echo "other:$x" ;;
              esac
              if [[ $x = b* ]]; then break 2; fi
            done
          done
          return "$?"
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
exit "$?"
