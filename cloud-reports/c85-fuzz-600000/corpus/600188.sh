x=ab
{
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      trap 'echo "ERR:$?:$x"' ERR
      for i in 1 2 3; do
        if [[ $x = b* ]]; then continue; fi
        (
          (
            x+=z
            printf '<%s>\n' "95:$x:$1:$#"
            [[ $x = a* ]]
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        :
      done
      trap - ERR
      return 3
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} >out 2>&1
echo "fd:$?"
cat out
echo "end:$?:$x"
