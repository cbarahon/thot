# HandTime online shop

Each student publishes a website and a REST API on AWS. The assessment calls these services from a VM and checks them against the contract of the [activity](HandTime_%20evoluci%C3%B3%20cap%20a%20una%20aplicaci%C3%B3%20cloud%20serverless%20_%20CAMPUS.pdf) (section 4.1, in Catalan). Students submit no files to Thot.

You need KVM and the public addresses of the students. The addresses in the `demo` class are invented and do not work. To try the assessment without AWS, use the [invented shops](fixture/README.md).

- [Professor guide](professor-guide.md): prepare the class, run, and read the results
- [Review worksheet](review_worksheet.md): what to look for in the six questions that you answer
- [Assessment](definition/assessment.yaml)

## What is assessed

| Part | Points in the final grade | What is checked |
| --- | ---: | --- |
| Website and contact form | 10% | The site is published; a complete message is accepted and an incomplete one is refused; the form uses the route `/contact` |
| Catalogue | 15% | List, fields, pages, search, category, one product, unknown product |
| Sessions | 10% | Cookie `handtime_session`, answer 401 without it, separate carts |
| Cart | 15% | Add, change, remove; subtotals and total calculated with the catalogue price |
| Orders | 20% | Creation, price and amounts, reading, empty cart afterwards, no access from another session |
| Errors and validation | 10% | Wrong quantities, not enough stock, unknown product, empty cart, incomplete order |
| Reviewed by the professor | 20% | Use in the browser, data in RDS, infrastructure, CloudWatch, documentation, explanation |

There are two grades out of 10. `automatic` uses the first six parts and is ready when the run ends. `final` also uses the reviews and stays pending until you answer them.

Change the points in `rubrics` and the percentages in `grades`, at the end of the assessment, and apply them with `thot run checks`.

## Decisions where the activity is not exact

- **Error codes.** The contract does not list them all, so any text in `error.code` is accepted. The HTTP status and `error.message` are checked.
- **400 or 422.** Both are accepted for wrong data. An empty cart can also give 409.
- **Contact form.** It is described before the contract, so any JSON answer with status 200 or 201 is accepted. A form that works in a route other than `/contact` loses 2 of the 10 points of its part.
- **Pages of the website.** Only `/` and `/contact.html` are requested, because the activity does not name the others. You see the rest in the browser.
- **Product.** The tests buy the first product with at least 5 units. Its identifier is not fixed.
- **Repeated orders.** The contract recommends `Idempotency-Key`. Thot does not send it: its key would be the same in every run, so a shop that remembers it would return the order of an earlier run.

`configuration.thot.yaml` is the first version of this example, kept for the [history of the project](../../docs/history/on-demand-architecture-migration/003-complete-tests-migration.md). Thot does not read it.
