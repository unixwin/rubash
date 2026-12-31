x=b
set -o pipefail
{
  (
    (
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      {
        read -r v
        for i in 1 2 3; do
          for j in a b; do
            echo "iter:$?:$i"
            outer() {
              local x=$1
              inner() {
                local v=$x
                (( n+=1 ))
                printf '<%s>\n' "22:$x:$i:$j"
                (exit 6)
                return 3
              }
              inner "$x" next && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer "$x" b
            if (( i > 1 )); then continue 2; fi
          done
        done
      } 3>out 2>&1 >&3 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      trap - RETURN
      exit "$?"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
