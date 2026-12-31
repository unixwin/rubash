# Observe division by zero and whether the next line runs
declare -i slots=2
slots='4/0'
echo "after:$?:$slots"
