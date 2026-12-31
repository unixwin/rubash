x=by
case "$x" in
  a*)
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        x+=a
        if [[ $x = a* ]]; then
          v=$(
            outer() {
              local x=$1
              inner() {
                local x=$1
                x+=z
                printf '<%s>\n' "93:$x:$i:$j"
                false
                return "$?"
              }
              inner a "$x" && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer "$x" b
          )
          echo "sub:$?:$v"
        else
          echo "no:$x"
        fi
        if (( i > 1 )); then break 2; fi
      done
    done
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
