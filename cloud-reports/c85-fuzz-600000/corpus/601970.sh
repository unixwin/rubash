x=ax
trap 'echo "RETURN:$?:$x" >&2' RETURN
{
  for ((i=1;i<=3;i++)); do
    :
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          (
            printf '%s\0' "70:$x"
            false
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        return 3
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer bx
    if [[ $x = b* ]]; then continue; fi
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - RETURN
exit "$?"
