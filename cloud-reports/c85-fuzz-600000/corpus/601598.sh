x=a
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    if (( i > 1 )); then break 2; fi
    trap 'echo "EXIT:$?:$x"' EXIT
    case "$x" in
      a*|b*)
        {
          if [[ -n $x ]]; then
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                (( n+=1 ))
                printf '<%s>\n' "40:$x:$1:$#"
                (exit 0)
                return 3
              }
              inner "$@" || echo "caught:$?"
              echo "fn:$?:$x"
            }
            outer ab "$x"
          else
            echo "no:$x"
          fi
        } 3>out 2>&1 >&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    x+=a
  done
done
exit "$?"
