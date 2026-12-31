x=b
set -o pipefail
{
  set -E
  trap 'echo "ERR:$?:$x"' ERR
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    for j in a b; do
      if [[ $x = b* ]]; then break 2; fi
      case "$x$i" in
        [ab]*)
          if [[ -n $x ]]; then
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                (( n+=1 ))
                printf '<%s>\n' "16:$x:$1:$#"
                [[ $x = a* ]]
                return 3
              }
              inner "$x" next
              echo "fn:$?:$x"
            }
            outer a b
          else
            echo "no:$x"
          fi
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      :
    done
  done
  trap - ERR
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
