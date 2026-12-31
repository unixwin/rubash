x=ax
case "$x" in
  a|b?)
    v=$(
      {
        read -r v
        (
          (
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                trap 'echo "RETURN:$?:$x" >&2' RETURN
                (( n+=1 ))
                printf '<%s>\n' "5:$x:$1:$#"
                (( n % 2 ))
                trap - RETURN
                return 0
              }
              inner a "$x" || echo "caught:$?"
              echo "fn:$?:$x"
            }
            outer ab "$x"
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      } &>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    )
    echo "sub:$?:$v"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
