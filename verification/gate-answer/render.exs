# Runs inside a Sacrum release. Takes each stored answer through the production
# output validator, execution history, prompt context and Liquid renderer.
alias Sacrum.Orchestrator.{ExecutionHistory, OutputValidator, PromptContext, PromptRenderer}
alias Sacrum.Repo.Schemas.{StepExecution, Task}

%{"schema" => schema, "prompts" => prompts, "answers" => answers} =
  "CASES" |> System.fetch_env!() |> Jason.decode!()

results =
  for answer <- answers do
    output = %{"summary" => answer}

    row = %{
      id: "gate",
      step_id: "gate-step",
      step_name: "ConfirmDelivery",
      status: "completed",
      output: Jason.encode!(output),
      structured?: true,
      visible: true,
      duration_ms: nil,
      inserted_at: ~U[2026-01-01 00:00:00Z]
    }

    next = %StepExecution{id: "next", step_id: "next-step", step_name: "FollowUp"}
    data = ExecutionHistory.build([row], next)
    context = PromptContext.build(%Task{}, data, nil, %{})

    rendered =
      Map.new(prompts, fn {name, prompt} ->
        {:ok, text} = PromptRenderer.render(prompt, context)
        {name, text}
      end)

    %{accepted: OutputValidator.validate_output(output, schema) == :ok, rendered: rendered}
  end

IO.puts("RESULTS " <> Jason.encode!(results))
