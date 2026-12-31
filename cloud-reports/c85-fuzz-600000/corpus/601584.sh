x=b
for ((i=1;i<=3;i++)); do
  for j in a b; do
    echo "iter:$?:$i"
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    {
      read -r v
      case "$x" in
        [ab]*)
          (
            set -m
            (
              set -o pipefail
              {
                x+=z
                printf '%s\0' "75:$x:$1:$#"
                false
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
              exit 0
            ) &
            wait "$!"
            echo "wait:$?"
          )
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
    trap - RETURN
    if (( i > 1 )); then continue 2; fi
  done
done
echo "end:$?:$x"
