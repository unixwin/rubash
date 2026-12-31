x=a
for ((i=1;i<=2;i++)); do
  for j in a b; do
    :
    outer() {
      local x=$1
      inner() {
        local x=$1
        trap 'echo "EXIT:$?:$x"' EXIT
        case "$x" in
          a|b?)
            x+=z
            printf '%s ' "41:$x:$1:$#"
            [[ $x = a* ]]
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    if (( i > 1 )); then break 2; fi
  done
done
