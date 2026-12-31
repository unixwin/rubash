x=ax
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    if [[ $x = b* ]]; then continue 2; fi
    case "$x" in
      a*)
        outer() {
          local x=$1
          inner() {
            local v=$x
            v=$(
              (( n+=1 ))
              printf '<%s>\n' "65:$x:$i:$j"
              :
            )
            echo "sub:$?:$v"
            return "$?"
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer a b
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    x+=a
  done
done
