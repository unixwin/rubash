x=by
for ((i=1;i<=2;i++)); do
  for j in a b; do
    case "$x" in
      a|b?)
        (
          (
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                {
                  x+=z
                  printf '<%s>\n' "5:$x:$1:$#"
                  [[ $x = a* ]]
                } 2>&1 >out
                echo "fd:$?"
                cat out
              }
              inner "$@" || echo "caught:$?"
              echo "fn:$?:$x"
            }
            outer "$x" b
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    if [[ $x = b* ]]; then continue 2; fi
    :
  done
done
exit "$?"
