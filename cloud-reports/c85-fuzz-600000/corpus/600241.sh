x=ax
v=$(
  if [[ -n $x ]]; then
    for i in 1 2 3; do
      for j in a b; do
        x+=a
        case "$x" in
          a*|b*)
            outer() {
              local x=$1
              inner() {
                local v=$x
                {
                  x+=z
                  printf '<%s>\n' "77:$?:$x"
                  (exit 5)
                } >>out 2>&1
                echo "fd:$?"
                cat out
                return 0
              }
              ! inner "$x" next
              echo "fn:$?:$x"
            }
            outer ab "$x"
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        if [[ $x = b* ]]; then continue 2; fi
      done
    done
  else
    echo "no:$x"
  fi
)
echo "sub:$?:$v"
