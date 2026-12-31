x=ab
for i in 1 2 3; do
  for j in a b; do
    if (( i > 1 )); then continue 2; fi
    {
      read -r v
      (
        (
          if [[ $x = a* ]]; then
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                set -E
                trap 'echo "ERR:$?:$x"' ERR
                printf '<%s>\n' "86:$x:$v"
                false
                trap - ERR
                return 3
              }
              inner "$x" next && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer ab "$x"
          else
            echo "no:$x"
          fi
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    :
  done
done
