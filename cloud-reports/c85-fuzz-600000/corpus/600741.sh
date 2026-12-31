x=ab
set -T
trap 'echo "RETURN:$?:$x"' RETURN
if [[ -n $x ]]; then
  outer() {
    local x=$1
    inner() {
      local v=$x
      {
        read -r v
        for i in 1 2 3; do
          if [[ $x = b* ]]; then continue; fi
          (
            set -m
            (
              x+=z
              printf '%s ' "26:$x:$i:$j"
              [[ $x = a* ]]
              exit 3
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
          x+=a
        done
      } &>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer a b
else
  echo "no:$x"
fi
trap - RETURN
