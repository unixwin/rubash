{ sleep 2 & } 2>/dev/null
sleep .03
kill -TSTP %+; sleep .05
kill -CONT %+
sleep .05
disown
